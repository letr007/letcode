use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use web_push_native::p256::SecretKey;

use super::auth::AuthManager;
use super::bridge::{ServerBridge, ServerInitialState};
use super::manager::WebSessions;
use super::protocol::{HistorySkills, ModelOptionView};
use super::push::{PushManager, PushNotificationPayload};
use super::routes::{
    AppState, AttachmentStore, GlobalState, build_global_router, build_router, build_worker_router,
    project_history_messages, project_shell_views,
};
use super::supervisor::local_access_url;
use crate::agent::request_builder::{HistoryToolCall, ModelReasoningEffort};
use crate::event_store::{TranscriptAssistantTurn, TranscriptEvent, TranscriptRecord};
use crate::model::service_tier::FastModeTier;
use crate::projection::user_content::{UserMessageContent, UserSkillMaterial};
use crate::session::engine::{SessionEngineCommand, SessionEngineControl};
use crate::session::permission::PermissionMode;
use crate::session::runner::{
    ModelCatalogEntry, ModelCatalogReasoning, SessionTransportEventSender,
};
use crate::session::{
    AssistantDeltaEvent, InteractionOutcome, PermissionRequestEvent, PermissionResponse,
    SessionEngine, SessionEngineProjection, SessionManager, SessionTransportEvent,
    ToolFinishedEvent, ToolOutcome, ToolStartedEvent, TurnOutcome,
};
use crate::session::{SessionFactory, SessionLaunch, StartedSession};
use crate::tool::{QuestionOption, QuestionRequest, QuestionSpec};

#[test]
fn wildcard_listeners_provide_a_loopback_url_for_local_access() {
    assert_eq!(
        local_access_url("0.0.0.0:8765".parse().unwrap()),
        "http://127.0.0.1:8765"
    );
    assert_eq!(
        local_access_url("[::]:8765".parse().unwrap()),
        "http://[::1]:8765"
    );
}

fn workspace_record(session_id: &str, workspace: &std::path::Path) -> TranscriptRecord {
    TranscriptRecord {
        session_id: session_id.to_owned(),
        sequence: 1,
        timestamp_ms: 99,
        context_branch_id: None,
        event: TranscriptEvent::SessionWorkspace {
            root: crate::event_store::workspace_root(workspace),
        },
    }
}

fn test_manager(workspace: &std::path::Path, sessions: &std::path::Path) -> SessionManager {
    std::fs::create_dir_all(sessions).unwrap();
    SessionManager::new(
        Arc::new(crate::workspace::Workspace::open(workspace).unwrap()),
        sessions.to_path_buf(),
    )
}

fn test_projection(initial: &ServerInitialState) -> SessionEngineProjection {
    SessionEngineProjection {
        session_id: initial.session_id.clone(),
        session_title: initial.session_title.clone(),
        model_id: initial.model_id.clone(),
        model_label: initial.model_label.clone(),
        permission_mode_label: initial.permission_mode.clone(),
        fast_mode_tier: initial.fast_mode_tier,
        api_key_configured: true,
        fake_client: initial.fake_client,
        redact_enabled: initial.redact_enabled,
    }
}

fn test_bridge(
    sessions: &std::path::Path,
    initial: ServerInitialState,
    push: Arc<PushManager>,
) -> (
    SessionEngine,
    Arc<ServerBridge>,
    SessionTransportEventSender,
) {
    let (engine, ingress, events) = SessionEngine::new_published_in(
        test_manager(&initial.workspace_dir, sessions),
        test_projection(&initial),
    );
    let details = ingress.handle().subscribe().unwrap().events;
    (
        engine,
        ServerBridge::start(ingress, details, initial, push),
        events,
    )
}

struct TestHarness {
    base_url: String,
    token: String,
    auth: Arc<AuthManager>,
    engine: SessionEngine,
    bridge: Arc<ServerBridge>,
    event_tx: SessionTransportEventSender,
    _tmp: TempDir,
    server_task: tokio::task::JoinHandle<()>,
}

impl TestHarness {
    async fn start(cors_origins: Vec<String>, push_enabled: bool, push_delay_secs: u64) -> Self {
        let tmp = TempDir::new().expect("temp dir");
        let sessions_dir = tmp.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        let workspace_dir = tmp.path().join("workspace");
        std::fs::create_dir_all(&workspace_dir).unwrap();

        let token = "test-master-token-123".to_string();
        let auth = Arc::new(AuthManager::new(Some(token.clone()), cors_origins).unwrap());
        let push = Arc::new(
            PushManager::load_or_create(tmp.path(), push_enabled, push_delay_secs).unwrap(),
        );
        let initial = ServerInitialState {
            workspace_dir: workspace_dir.clone(),
            session_id: "sess-test-1".to_string(),
            session_title: Some("Initial".to_string()),
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            reasoning_effort: Some(ModelReasoningEffort::Medium),
            permission_mode: "default".to_string(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: vec![ModelOptionView {
                id: "openai/gpt-5".to_string(),
                label: "GPT-5".to_string(),
                context_window_tokens: Some(128_000),
                supports_input_images: true,
                supports_input_pdf: true,
                default_reasoning_effort: Some("medium".to_string()),
                reasoning_efforts: vec![
                    "low".to_string(),
                    "medium".to_string(),
                    "high".to_string(),
                ],
            }],
        };

        let (engine, bridge, event_tx) = test_bridge(&sessions_dir, initial, push.clone());
        let state = AppState {
            auth: auth.clone(),
            sessions: WebSessions::from_single(bridge.clone()),
            push,
            attachments: Arc::new(AttachmentStore::default()),
            config_path: tmp.path().join("letcode.toml"),
            web_enabled: false,
        };
        let router = build_router(state);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });

        Self {
            base_url: format!("http://{addr}"),
            token,
            auth,
            engine,
            bridge,
            event_tx,
            _tmp: tmp,
            server_task,
        }
    }

    fn instance_url(&self, path: &str) -> String {
        let separator = if path.contains('?') { '&' } else { '?' };
        format!(
            "{}{path}{separator}instance_id={}",
            self.base_url,
            self.bridge.snapshot().instance_id
        )
    }

    fn workspace_image_url(&self, path: &str) -> reqwest::Url {
        let mut url =
            reqwest::Url::parse(&format!("{}/v1/workspace-image", self.base_url)).unwrap();
        url.query_pairs_mut().append_pair("path", path);
        url
    }

    fn client(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("http client")
    }
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        self.server_task.abort();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_a_task_via_http_keeps_the_turn_and_returns_shell_wait_output() {
    use crate::tool::{ToolExecutionContext, ToolRegistry};

    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let session = "sess-test-1";
    let tasks = harness
        .bridge
        .session_manager()
        .get(session)
        .unwrap()
        .shell_tasks();
    let mut context = ToolExecutionContext::default();
    context.shell_tasks = Some(Arc::new(tasks.clone()));
    context.session_id = Some(session.into());
    let registry = ToolRegistry::default_tools();
    let start = |command: &'static str| {
        registry.call_with_context(
            crate::tool::names::TOOL_SHELL_EXEC,
            json!({ "command": command, "background": true }),
            context.clone(),
        )
    };
    harness
        .event_tx
        .send(SessionTransportEvent::TurnStarted)
        .unwrap();
    let target = start("printf kept-output; exec sleep 30").await;
    let sibling = start("exec sleep 30").await;
    let target = target.data.as_ref().unwrap()["task_id"].as_str().unwrap();
    let sibling = sibling.data.as_ref().unwrap()["task_id"].as_str().unwrap();
    let client = harness.client();
    let state_url = format!("{}/v1/state", harness.base_url);
    let wait_for_target = async |present: bool| {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state: Value = client
                    .get(&state_url)
                    .bearer_auth(&harness.token)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                let tasks = state["tasks"].as_array().unwrap();
                if tasks.iter().any(|task| task["id"] == target) == present
                    && tasks
                        .iter()
                        .any(|task| task["id"] == sibling && task["status"] == "running")
                {
                    assert_eq!(state["session"]["status"], "running");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    };
    wait_for_target(true).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let result = registry
                .call_with_context(
                    crate::tool::names::TOOL_SHELL_OUTPUT,
                    json!({"task_id": target}),
                    context.clone(),
                )
                .await;
            if result.data.is_some_and(|data| {
                data["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("kept-output"))
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let url = format!("{}/v1/tasks/shell/{target}", harness.base_url);
    let response = client
        .delete(&url)
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = client
        .delete(harness.instance_url(&format!("/v1/tasks/shell/{target}?session_id={session}")))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let result = registry
        .call_with_context(
            crate::tool::names::TOOL_SHELL_WAIT,
            json!({"task_id": target, "timeout_secs": 5}),
            context,
        )
        .await;
    assert!(result.ok, "{result:?}");
    let output = result.data.unwrap();
    assert_eq!(output["state"], "killed");
    assert_eq!(output["reason"], "cancelled");
    assert_eq!(output["text"], "kept-output");
    wait_for_target(false).await;
    tasks.shutdown().await;
}

#[tokio::test]
async fn compaction_returns_to_the_current_turn_or_idle_state() {
    use super::protocol::SessionRunStatus::{Compacting, Idle, Running};
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let (_, _, _, mut updates) = h.bridge.replay_and_subscribe(None, None);
    for (event, status) in [
        (SessionTransportEvent::ManualCompactionStarted, Compacting),
        (SessionTransportEvent::CompactionCancelled, Idle),
        (SessionTransportEvent::TurnStarted, Running),
        (SessionTransportEvent::CompactionStarted, Compacting),
        (
            SessionTransportEvent::CompactionCommitted { summary: None },
            Running,
        ),
    ] {
        h.event_tx.send(event).unwrap();
        tokio::time::timeout(Duration::from_secs(2), updates.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(h.bridge.snapshot().session.status, status);
    }
}

#[tokio::test]
async fn output_token_rate_reaches_stream_and_snapshot_with_provider_timing() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let (_, _, _, mut updates) = h.bridge.replay_and_subscribe(None, None);
    let usage = crate::session::TokenUsageEvent::with_breakdown(500, 1_000, 200, 300, 0)
        .with_output_duration_ms(Some(2_000));
    h.event_tx
        .send(SessionTransportEvent::TokenUsage(usage))
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), updates.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.event_type, "output_token_rate");
    assert_eq!(event.payload, 150);
    assert_eq!(h.bridge.snapshot().output_token_rate, Some(150));
}

#[tokio::test]
async fn prompt_composition_reaches_stream_and_snapshot_with_usage_updates() {
    use crate::session::event::TokenUsageEvent;

    let tmp = TempDir::new().unwrap();
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let (_engine, bridge, event_tx) = test_bridge(
        &tmp.path().join("sessions"),
        ServerInitialState {
            workspace_dir: tmp.path().to_path_buf(),
            session_id: "ctx-session".into(),
            session_title: None,
            model_id: "openai/gpt-5".into(),
            model_label: "GPT-5".into(),
            reasoning_effort: None,
            permission_mode: "default".into(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: Vec::new(),
        },
        push,
    );
    let handle = bridge.session_manager().get("ctx-session").unwrap();
    let (_, _, _, mut events) = bridge.replay_and_subscribe(None, None);
    let prepared = TokenUsageEvent::with_breakdown(1000, 128000, 1000, 0, 0)
        .with_prompt_composition(vec![
            crate::agent::PromptCompositionEntry {
                category: "system".into(),
                estimated_tokens: 400,
                segments: 1,
            },
            crate::agent::PromptCompositionEntry {
                category: "tools".into(),
                estimated_tokens: 600,
                segments: 2,
            },
        ]);
    for (event, expected_used) in [
        (
            SessionTransportEvent::PreparedTokenUsage(prepared.clone()),
            1000,
        ),
        (
            SessionTransportEvent::TokenUsage(TokenUsageEvent::with_breakdown(
                1500, 128000, 1200, 300, 200,
            )),
            1500,
        ),
        (SessionTransportEvent::PreparedTokenUsage(prepared), 1500),
        (
            SessionTransportEvent::SessionTokenUsage(TokenUsageEvent::with_breakdown(
                1100, 128000, 1100, 0, 0,
            )),
            1100,
        ),
    ] {
        event_tx.send(event).unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.event_type, "token_usage");
        assert_eq!(event.payload["used_tokens"], expected_used);
        assert_eq!(event.payload["prompt_composition"][0]["category"], "system");
        assert_eq!(
            event.payload["prompt_composition"][1]["estimated_tokens"],
            600
        );
        let latest = handle.subscribe().unwrap().view.token_usage.unwrap();
        assert_eq!(latest.used_tokens, expected_used);
        assert_eq!(latest.prompt_composition.len(), 2);
        let usage = bridge.snapshot().token_usage.unwrap();
        assert_eq!(usage.used_tokens, expected_used);
        assert_eq!(usage.prompt_composition.len(), 2);
    }
    bridge.shutdown();
    bridge.join().await;
}

#[tokio::test]
async fn auth_pairing_cookie_rate_limit_and_origin_guards() {
    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let client = harness.client();

    let health = client
        .get(format!("{}/v1/health", harness.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    let health_body: Value = health.json().await.unwrap();
    assert_eq!(health_body["ok"], true);
    assert_eq!(health_body["protocol_version"], 1);

    let unauth = client
        .get(format!("{}/v1/state", harness.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let authed = client
        .get(format!("{}/v1/state", harness.base_url))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap();
    assert_eq!(authed.status(), StatusCode::OK);

    // Single-use 60s pairing code exchanges into HttpOnly cookie with Secure under HTTPS proxy
    let code = harness.auth.issue_pair_code().unwrap();
    let pair_resp = client
        .post(format!("{}/v1/auth/pair", harness.base_url))
        .header("x-forwarded-proto", "https")
        .json(&json!({ "code": code }))
        .send()
        .await
        .unwrap();
    assert_eq!(pair_resp.status(), StatusCode::NO_CONTENT);
    let set_cookie = pair_resp
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    assert!(set_cookie.contains("Secure"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

    // Second use of the same code is rejected
    let reuse = client
        .post(format!("{}/v1/auth/pair", harness.base_url))
        .json(&json!({ "code": code }))
        .send()
        .await
        .unwrap();
    assert_eq!(reuse.status(), StatusCode::UNAUTHORIZED);

    // Cookie authorizes state, logout invalidates it
    let by_cookie = client
        .get(format!("{}/v1/state", harness.base_url))
        .header("cookie", &cookie_pair)
        .send()
        .await
        .unwrap();
    assert_eq!(by_cookie.status(), StatusCode::OK);

    let logout = client
        .post(format!("{}/v1/auth/logout", harness.base_url))
        .header("cookie", &cookie_pair)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);

    let after_logout = client
        .get(format!("{}/v1/state", harness.base_url))
        .header("cookie", &cookie_pair)
        .send()
        .await
        .unwrap();
    assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);

    // Cross-origin mutating request rejected when not in cors_origins
    let csrf = client
        .post(format!("{}/v1/interrupt", harness.base_url))
        .bearer_auth(&harness.token)
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(csrf.status(), StatusCode::FORBIDDEN);

    // Expired pairing code fails
    let expired = harness
        .auth
        .issue_pair_code_with_ttl(Duration::from_millis(1))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(15)).await;
    assert!(
        harness
            .auth
            .exchange_pair_code(&expired, IpAddr::from([127, 0, 0, 2]))
            .is_err()
    );

    // Rate limit kicks in after 10 failures
    let ip = IpAddr::from([10, 0, 0, 9]);
    for _ in 0..10 {
        assert_eq!(
            harness.auth.login_with_token("wrong", ip),
            Err(super::auth::AuthError::InvalidCredentials)
        );
    }
    assert_eq!(
        harness.auth.login_with_token(&harness.token, ip),
        Err(super::auth::AuthError::RateLimited)
    );
}

struct TestEventStream {
    response: reqwest::Response,
    buffer: String,
}

impl TestEventStream {
    fn new(response: reqwest::Response) -> Self {
        assert_eq!(response.status(), StatusCode::OK);
        Self {
            response,
            buffer: String::new(),
        }
    }

    async fn next(&mut self, expected: &str) -> Value {
        let frame = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(end) = self.buffer.find("\n\n") {
                    break self.buffer.drain(..end + 2).collect::<String>();
                }
                let chunk = self.response.chunk().await.unwrap().expect("SSE event");
                self.buffer.push_str(&String::from_utf8_lossy(&chunk));
            }
        })
        .await
        .unwrap();
        assert!(
            frame.starts_with(&format!("event: {expected}\n")),
            "{frame}"
        );
        if matches!(
            expected,
            "session_list" | "session_status_changed" | "child_session_output"
        ) {
            assert!(!frame.lines().any(|line| line.starts_with("id:")));
        }
        let payload = frame
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap();
        serde_json::from_str(payload).unwrap()
    }
}

#[tokio::test]
async fn child_outputs_are_scoped_to_the_open_drawer_and_keep_the_parent_cursor() {
    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let parent = harness.bridge.session_manager().get("sess-test-1").unwrap();
    let (_, _, _, mut parent_events) = harness.bridge.replay_and_subscribe(None, None);
    let first = crate::session::register_test_child(&parent, "child-1", "run-1");
    let second = crate::session::register_test_child(&parent, "child-2", "run-2");
    for _ in 0..2 {
        assert_eq!(
            parent_events.recv().await.unwrap().event_type,
            "child_session_activity"
        );
    }
    let view = harness.bridge.snapshot();
    let open = |child: &str| {
        let request = harness.client().get(format!(
            "{}/v1/events?session_id=sess-test-1&instance_id={}&after_seq={}&child_session_id={child}",
            harness.base_url, view.instance_id, view.latest_seq,
        )).bearer_auth(&harness.token);
        async move {
            let mut events = TestEventStream::new(request.send().await.unwrap());
            events.next("session_list").await;
            events.next("connected").await;
            events
        }
    };
    first
        .events()
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("prefix"),
        ))
        .unwrap();
    let (mut left, mut right) = tokio::join!(open("child-1"), open("child-2"));
    let snapshot = left.next("child_session_output").await;
    assert_eq!(
        snapshot["output"]["active_turn"]["steps"][0]["assistant_text"],
        "prefix"
    );
    assert_eq!(
        right.next("child_session_output").await["output"]["active_turn"]["steps"],
        json!([])
    );
    first
        .events()
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("left"),
        ))
        .unwrap();
    second
        .events()
        .send(SessionTransportEvent::ReasoningDelta(
            crate::session::ReasoningDeltaEvent::new("r", "right"),
        ))
        .unwrap();
    let left_delta = left.next("child_session_output").await;
    assert_eq!(
        left_delta["child_instance_id"],
        snapshot["child_instance_id"]
    );
    assert_eq!(left_delta["output"]["delta"], "left");
    let right_delta = right.next("child_session_output").await;
    assert_eq!(right_delta["child_session_id"], "child-2");
    assert_eq!(right_delta["output"]["delta"], "right");
    assert_eq!(harness.bridge.snapshot().latest_seq, view.latest_seq);
}

#[tokio::test]
async fn sse_coalescing_order_replay_and_resync() {
    let mut harness = TestHarness::start(Vec::new(), false, 5).await;
    let client = harness.client();
    let (_, cursor, _, mut updates) = harness.bridge.replay_and_subscribe(None, None);

    harness
        .event_tx
        .send(SessionTransportEvent::TurnStarted)
        .unwrap();
    harness
        .event_tx
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::with_message_id("m1", "hel"),
        ))
        .unwrap();
    harness
        .event_tx
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::with_message_id("m1", "lo"),
        ))
        .unwrap();
    // Non-delta event must flush the pending coalesced assistant delta before itself
    harness
        .event_tx
        .send(SessionTransportEvent::ToolStarted(ToolStartedEvent {
            call_id: "c1".to_string(),
            name: "shell__exec".to_string(),
            summary: "cargo test".to_string(),
            arguments: Some(r#"{"command":"cargo test"}"#.to_string()),
        }))
        .unwrap();
    harness
        .event_tx
        .send(SessionTransportEvent::ToolFinished(ToolFinishedEvent {
            duration_ms: None,
            call_id: "c1".to_string(),
            name: "shell__exec".to_string(),
            summary: "cargo test".to_string(),
            outcome: ToolOutcome::Success,
            output: Some("ok".to_string()),
        }))
        .unwrap();
    harness
        .event_tx
        .send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        })
        .unwrap();

    tokio::time::timeout(Duration::from_secs(2), async move {
        for seq in cursor + 1.. {
            let event = updates.recv().await.unwrap();
            assert_eq!(event.seq, seq);
            if event.event_type == "turn_finished" {
                break;
            }
        }
    })
    .await
    .unwrap();

    // Replay from seq 1 (after turn_started) using Last-Event-ID
    let resp = client
        .get(harness.instance_url("/v1/events?session_id=sess-test-1"))
        .bearer_auth(&harness.token)
        .header("last-event-id", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mut stream = resp.bytes_stream();
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(chunk))) =
            tokio::time::timeout(Duration::from_millis(200), stream.next()).await
        {
            collected.push_str(&String::from_utf8_lossy(&chunk));
            if collected.contains("event: turn_finished") {
                break;
            }
        }
    }
    let pos_delta = collected
        .find("event: assistant_delta")
        .expect("assistant_delta");
    let pos_tool_start = collected.find("event: tool_started").expect("tool_started");
    let pos_tool_finish = collected
        .find("event: tool_finished")
        .expect("tool_finished");
    let pos_turn_finish = collected
        .find("event: turn_finished")
        .expect("turn_finished");
    assert!(pos_delta < pos_tool_start);
    assert!(pos_tool_start < pos_tool_finish);
    assert!(pos_tool_finish < pos_turn_finish);
    assert!(collected.contains(r#""delta":"hello""#));

    let instance = harness.bridge.snapshot().instance_id;
    assert!(collected.contains(&format!(r#""instance_id":"{instance}""#)));
    for (suffix, reason) in [
        ("&instance_id=old", "instance_changed"),
        ("", "instance_required"),
    ] {
        let response = client
            .get(format!(
                "{}/v1/events?session_id=sess-test-1&after_seq=1{suffix}",
                harness.base_url
            ))
            .bearer_auth(&harness.token)
            .send()
            .await
            .unwrap();
        let body = tokio::time::timeout(Duration::from_secs(2), response.text())
            .await
            .unwrap()
            .unwrap();
        assert!(
            body.contains("event: resync_required") && body.contains(reason),
            "{body}"
        );
        assert!(!body.contains("assistant_delta"));
    }

    // Drop SSE stream and confirm engine was NOT shut down
    drop(stream);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(harness.engine.try_recv_control().is_err());

    // Cursor ahead of server triggers resync_required
    let resync_resp = client
        .get(harness.instance_url("/v1/events?session_id=sess-test-1&after_seq=99999"))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap();
    let text = tokio::time::timeout(Duration::from_secs(1), resync_resp.text())
        .await
        .unwrap()
        .unwrap();
    assert!(text.starts_with("event: session_list"));
    assert!(text.contains("event: resync_required"));
}

#[tokio::test]
async fn live_timing_matches_snapshot_during_approval_and_on_completion() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let (_, _, _, mut events) = h.bridge.replay_and_subscribe(None, None);
    let (tx, _rx) = oneshot::channel();
    let id = h.bridge.session_manager().test_permission(tx, false);
    let next = |event| h.event_tx.send(event).unwrap();
    next(SessionTransportEvent::TurnStarted);
    next(SessionTransportEvent::PermissionRequested {
        id,
        event: PermissionRequestEvent::new("a", "fs__write", "write"),
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut start = None;
        let mut waited = None;
        loop {
            let event = events.recv().await.unwrap();
            let payload = &event.payload;
            match event.event_type.as_str() {
                "turn_started" => start = payload["timing"]["started_at_ms"].as_u64(),
                "permission_requested" => {
                    let snapshot = h.bridge.snapshot().active_turn.unwrap().timing.unwrap();
                    assert_eq!(Some(snapshot.started_at_ms), start);
                    assert!(snapshot.waiting_since_ms.is_some());
                    assert_eq!(payload["turn_timing"], json!(snapshot));
                    next(SessionTransportEvent::InteractionEnded {
                        id,
                        outcome: InteractionOutcome::Permission(PermissionResponse::AllowOnce),
                    });
                }
                "permission_resolved" => {
                    let timing = h.bridge.snapshot().active_turn.unwrap().timing.unwrap();
                    assert!(timing.waiting_since_ms.is_none());
                    assert_eq!(payload["turn_timing"], json!(timing));
                    waited = Some(timing.waiting_ms);
                    next(SessionTransportEvent::TurnFinished {
                        outcome: TurnOutcome::Completed,
                    });
                }
                "turn_finished" => {
                    assert!(h.bridge.snapshot().active_turn.is_none());
                    let timing = &payload["timing"];
                    assert_eq!(timing["started_at_ms"].as_u64(), start);
                    assert_eq!(timing["waiting_ms"].as_u64(), waited);
                    assert!(timing["finished_at_ms"].as_u64().unwrap() >= start.unwrap());
                    assert_eq!(timing["outcome"], "completed");
                    break;
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn pending_permission_and_question_survive_reconnect_and_are_idempotent() {
    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let client = harness.client();
    let manager = harness.bridge.session_manager();
    let (_, _, _, mut events) = harness.bridge.replay_and_subscribe(None, None);
    let (perm_tx, perm_rx) = oneshot::channel();
    let permission_id = manager.test_permission(perm_tx, false);
    harness
        .event_tx
        .send(SessionTransportEvent::ChildPermissionRequested {
            id: permission_id,
            child_session_id: "child-1".to_string(),
            agent_name: Some("fixer".to_string()),
            parent_tool_call_id: Some("call-parent".to_string()),
            event: PermissionRequestEvent::new("call-1", "shell__exec", "run cargo check"),
        })
        .unwrap();

    let (q_tx, q_rx) = oneshot::channel();
    let request = QuestionRequest {
        questions: vec![QuestionSpec {
            question: "Pick one?".to_string(),
            header: "Choice".to_string(),
            options: vec![QuestionOption {
                label: "A".to_string(),
                description: "Option A".to_string(),
            }],
            multiple: false,
        }],
    };
    let question_id = manager.test_question(q_tx, &request);
    harness
        .event_tx
        .send(SessionTransportEvent::ChildQuestionRequested {
            id: question_id,
            request,
            child_session_id: "child-1".into(),
        })
        .unwrap();

    let (other_tx, other_rx) = oneshot::channel();
    let other_id = manager.test_permission(other_tx, false);
    harness
        .event_tx
        .send(SessionTransportEvent::PermissionRequested {
            id: other_id,
            event: PermissionRequestEvent::new("call-1", "fs__write", "save file"),
        })
        .unwrap();
    manager
        .respond_permission(other_id, PermissionResponse::AllowOnce)
        .unwrap();
    assert_eq!(other_rx.await.unwrap(), PermissionResponse::AllowOnce);
    for _ in 0..2 {
        harness
            .event_tx
            .send(SessionTransportEvent::InteractionEnded {
                id: other_id,
                outcome: InteractionOutcome::Permission(PermissionResponse::AllowOnce),
            })
            .unwrap();
    }
    harness
        .event_tx
        .send(SessionTransportEvent::PermissionResolved(
            crate::session::PermissionResolutionEvent::approved("call-1"),
        ))
        .unwrap();
    harness
        .event_tx
        .send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        })
        .unwrap();
    let resolved = tokio::time::timeout(Duration::from_secs(2), async {
        let mut resolved = Vec::new();
        loop {
            let event = events.recv().await.unwrap();
            match event.event_type.as_str() {
                "permission_resolved" => resolved.push(event.payload.clone()),
                "turn_finished" => break resolved,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0]["tool_name"], "fs__write");
    assert_eq!(resolved[0]["decision"], "allow_once");

    let snap: Value = client
        .get(format!("{}/v1/state", harness.base_url))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(snap["pending_permissions"].as_array().unwrap().len(), 1);
    assert_eq!(snap["pending_permissions"][0]["agent_name"], "fixer");
    let perm_id = snap["pending_permissions"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let q_id = snap["pending_questions"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();

    assert_eq!(perm_id, format!("perm-{permission_id}"));
    assert_eq!(q_id, format!("q-{question_id}"));
    assert_eq!(snap["pending_questions"][0]["child_session_id"], "child-1");

    // allow_always is rejected when can_allow_always is false
    let bad_perm = client
        .post(format!("{}/v1/permissions/{perm_id}", harness.base_url))
        .bearer_auth(&harness.token)
        .json(&json!({ "decision": "allow_always" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_perm.status(), StatusCode::BAD_REQUEST);

    // First valid answer succeeds, duplicate returns 409 Conflict
    let ok_perm = client
        .post(format!("{}/v1/permissions/{perm_id}", harness.base_url))
        .bearer_auth(&harness.token)
        .json(&json!({ "decision": "allow_once" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_perm.status(), StatusCode::OK);
    assert_eq!(perm_rx.await.unwrap(), PermissionResponse::AllowOnce);

    let dup_perm = client
        .post(format!("{}/v1/permissions/{perm_id}", harness.base_url))
        .bearer_auth(&harness.token)
        .json(&json!({ "decision": "deny" }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_perm.status(), StatusCode::CONFLICT);

    let bad_q = client
        .post(format!("{}/v1/questions/{q_id}", harness.base_url))
        .bearer_auth(&harness.token)
        .json(&json!({ "action": "answer", "answers": [["A", "Custom"]] }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_q.status(), StatusCode::BAD_REQUEST);

    let ok_q = client
        .post(format!("{}/v1/questions/{q_id}", harness.base_url))
        .bearer_auth(&harness.token)
        .json(&json!({ "action": "answer", "answers": [["A"]] }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_q.status(), StatusCode::OK);
    assert_eq!(q_rx.await.unwrap().unwrap().answers, vec![vec!["A"]]);

    let dup_q = client
        .post(format!("{}/v1/questions/{q_id}", harness.base_url))
        .bearer_auth(&harness.token)
        .json(&json!({ "action": "cancel" }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_q.status(), StatusCode::CONFLICT);
    let snapshot = harness.bridge.snapshot();
    assert!(snapshot.pending_permissions.is_empty());
    assert!(snapshot.pending_questions.is_empty());
}

#[tokio::test]
async fn concurrent_prompt_retries_share_rejection_and_can_resubmit() {
    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let (tx, rx) = oneshot::channel::<()>();
    let first = harness.bridge.submit_once("shared", async move {
        rx.await.unwrap();
        Err(super::protocol::ApiError::bad_request("invalid prompt"))
    });
    let duplicate = harness.bridge.submit_once("shared", async {
        panic!("only the first submission prepares the prompt")
    });
    tokio::pin!(first, duplicate);
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    assert!(futures_util::poll!(duplicate.as_mut()).is_pending());
    tx.send(()).unwrap();
    assert_eq!(first.await.unwrap_err().status, StatusCode::BAD_REQUEST);
    assert_eq!(duplicate.await.unwrap_err().status, StatusCode::BAD_REQUEST);
    let (send, receive) = oneshot::channel();
    let (ready, wait) = oneshot::channel();
    let pending = harness.bridge.submit_once("shared", async move {
        send.send(()).unwrap();
        wait.await.unwrap();
        Ok(())
    });
    let mut pending = Box::pin(pending);
    assert!(futures_util::poll!(pending.as_mut()).is_pending());
    receive.await.unwrap();
    drop(pending);
    ready.send(()).unwrap();
    harness
        .bridge
        .submit_once("shared", async {
            panic!("a disconnected submitter cannot cause a second execution")
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn workspace_image_requires_auth_and_serves_original_bytes_with_safe_headers() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let root = h._tmp.path().join("workspace");
    let png = "截图 1.png";
    image::RgbaImage::new(2, 1).save(root.join(png)).unwrap();
    std::fs::write(
        root.join("icon.svg"),
        br#"<?xml version="1.0"?><?editor note?><svg xmlns="http://www.w3.org/2000/svg"><circle r="1"/></svg>"#,
    )
    .unwrap();

    let unauth = client.get(h.workspace_image_url(png)).send().await.unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    for (path, mime) in [(png, "image/png"), ("icon.svg", "image/svg+xml")] {
        let expected = std::fs::read(root.join(path)).unwrap();
        let response = client
            .get(h.workspace_image_url(path))
            .bearer_auth(&h.token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let header = |name: &str| response.headers()[name].to_str().unwrap();
        assert_eq!(header("content-type").split(';').next(), Some(mime));
        assert_eq!(header("x-content-type-options"), "nosniff");
        assert_eq!(header("cross-origin-resource-policy"), "same-origin");
        let csp = header("content-security-policy");
        assert!(csp.split(';').any(|d| d.trim() == "sandbox"), "{csp}");
        let cache = header("cache-control");
        for directive in ["private", "no-store"] {
            assert!(cache.split(',').any(|d| d.trim() == directive), "{cache}");
        }
        if mime == "image/svg+xml" {
            assert_eq!(
                header("content-disposition").split(';').next(),
                Some("attachment")
            );
        }
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            expected.as_slice()
        );
    }
}

#[tokio::test]
async fn workspace_image_rejects_unsafe_paths_and_invalid_or_oversized_files() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let root = h._tmp.path().join("workspace");
    let inside = root.join("pixel.png");
    let outside = h._tmp.path().join("outside.png");
    let pixel = image::RgbaImage::new(1, 1);
    pixel.save(&inside).unwrap();
    pixel.save(&outside).unwrap();
    pixel.save(root.join(r".\pixel.png")).unwrap();
    std::fs::create_dir(root.join("folder.png")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link.png")).unwrap();
        std::os::unix::fs::symlink(h._tmp.path(), root.join("other")).unwrap();
    }
    std::fs::write(root.join("fake.png"), b"not an image").unwrap();
    std::fs::write(root.join("partial.svg"), b"<svg><circle/>").unwrap();
    std::fs::copy(&inside, root.join("wrong.jpg")).unwrap();
    let large = root.join("large.png");
    pixel.save(&large).unwrap();
    std::fs::File::options()
        .write(true)
        .open(large)
        .unwrap()
        .set_len(20 * 1024 * 1024 + 1)
        .unwrap();

    for path in [
        inside.to_str().unwrap(),
        "../outside.png",
        "folder.png/../pixel.png",
        r".\pixel.png",
        "folder.png",
        #[cfg(unix)]
        "link.png",
        #[cfg(unix)]
        "other/outside.png",
        "fake.png",
        "partial.svg",
        "wrong.jpg",
        "large.png",
    ] {
        let response = client
            .get(h.workspace_image_url(path))
            .bearer_auth(&h.token)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_client_error(), "{path}: {response:?}");
    }
}

#[tokio::test]
async fn attachments_prompt_dedup_and_settings_dispatch() {
    let mut harness = TestHarness::start(Vec::new(), false, 5).await;
    let client = harness.client();

    // Upload image via multipart (manual multipart body so reqwest doesn't need multipart feature)
    let boundary = "----letcodeTestBoundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13]);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let upload = client
        .post(format!("{}/v1/attachments", harness.base_url))
        .bearer_auth(&harness.token)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(upload.status(), StatusCode::CREATED);
    let upload_json: Value = upload.json().await.unwrap();
    let att_id = upload_json["attachment_id"].as_str().unwrap().to_string();

    for (query, status) in [
        ("", StatusCode::BAD_REQUEST),
        ("?instance_id=stale", StatusCode::CONFLICT),
    ] {
        let response = client.post(format!("{}/v1/prompts{query}", harness.base_url))
            .bearer_auth(&harness.token)
            .json(&json!({"session_id": "sess-test-1", "submission_id": "sub-1", "attachment_ids": [att_id]}))
            .send().await.unwrap();
        assert_eq!(response.status(), status);
    }
    assert!(harness.engine.try_recv_control().is_err());

    let first = client
        .post(harness.instance_url("/v1/prompts"))
        .bearer_auth(&harness.token)
        .json(&json!({
            "session_id": "sess-test-1",
            "submission_id": "sub-1",
            "text": "check screenshot",
            "attachment_ids": [att_id],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::ACCEPTED);

    let second = client
        .post(harness.instance_url("/v1/prompts"))
        .bearer_auth(&harness.token)
        .json(&json!({
            "session_id": "sess-test-1",
            "submission_id": "sub-1",
            "text": "check screenshot",
            "attachment_ids": [att_id],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::ACCEPTED);

    let from_history = client
        .post(harness.instance_url("/v1/sessions/sess-test-1/messages/seq-1/retry"))
        .bearer_auth(&harness.token)
        .json(&json!({"submission_id":"sub-1"}))
        .send()
        .await
        .unwrap();
    assert_eq!(from_history.status(), StatusCode::ACCEPTED);

    let cmd = harness.engine.recv_control().await.unwrap();
    match cmd {
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SubmitPrompt(sub),
        )) => {
            assert_eq!(sub.id, "sub-1");
            assert_eq!(sub.content.text, "check screenshot");
            assert_eq!(sub.content.attachments.len(), 1);
        }
        other => panic!("unexpected command: {other:?}"),
    }
    assert!(harness.engine.try_recv_control().is_err());

    // Settings update dispatches expected commands
    let patch = client
        .patch(harness.instance_url("/v1/settings?session_id=sess-test-1"))
        .bearer_auth(&harness.token)
        .json(&json!({
            "model_id": "openai/gpt-5",
            "reasoning_effort": "high",
            "permission_mode": "auto",
            "fast_mode": "fast",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch.status(), StatusCode::ACCEPTED);

    assert!(matches!(
        harness.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::SetModel(m))) if m == "openai/gpt-5"
    ));
    assert!(matches!(
        harness.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetReasoningEffort(ModelReasoningEffort::High)
        ))
    ));
    assert!(matches!(
        harness.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetPermissionMode(PermissionMode::Auto)
        ))
    ));
    assert!(matches!(
        harness.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetFastMode(Some(FastModeTier::Fast))
        ))
    ));
    let patch = client
        .patch(harness.instance_url("/v1/settings?session_id=sess-test-1"))
        .bearer_auth(&harness.token)
        .json(&json!({"reasoning_effort": "persistent"}))
        .send()
        .await
        .unwrap();
    assert_eq!(patch.status(), StatusCode::ACCEPTED);
    assert!(matches!(
        harness.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetReasoningEffort(level)
        )) if level.as_str() == "persistent"
    ));
}

#[tokio::test]
async fn web_push_persists_vapid_and_prunes_410_subscription() {
    let tmp = TempDir::new().unwrap();
    let manager = PushManager::load_or_create(tmp.path(), true, 0).unwrap();
    let pub_key_1 = manager.public_key().expect("public key");

    let store_path = tmp.path().join("web_push.json");
    assert!(store_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&store_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Reloading reuses the same VAPID key pair
    let reloaded = PushManager::load_or_create(tmp.path(), true, 0).unwrap();
    assert_eq!(reloaded.public_key().as_deref(), Some(pub_key_1.as_str()));

    // Start mock push endpoint that returns 410 Gone
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let mock_app = Router::new().route(
        "/push",
        post(move |headers: axum::http::HeaderMap| {
            let hits = hits_clone.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert!(auth.starts_with("vapid "));
                StatusCode::GONE
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let mock_task = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    // Generate valid P-256 subscription keys
    let mut sk_bytes = [0u8; 32];
    sk_bytes[31] = 7;
    let secret = SecretKey::from_slice(&sk_bytes).unwrap();
    let pub_bytes = secret.public_key().to_sec1_bytes();
    let p256dh = URL_SAFE_NO_PAD.encode(pub_bytes);
    let auth_secret = URL_SAFE_NO_PAD.encode([42u8; 16]);
    let endpoint = format!("http://{mock_addr}/push");

    reloaded
        .subscribe(endpoint.clone(), p256dh, auth_secret)
        .unwrap();
    reloaded
        .send_notification(PushNotificationPayload {
            kind: "turn_finished".to_string(),
            title: "letcode".to_string(),
            body: "done".to_string(),
            session_id: "s1".to_string(),
            request_id: None,
            url: "/".to_string(),
        })
        .await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Second send should not hit endpoint because 410 pruned the subscription
    reloaded
        .send_notification(PushNotificationPayload {
            kind: "turn_finished".to_string(),
            title: "letcode".to_string(),
            body: "done".to_string(),
            session_id: "s1".to_string(),
            request_id: None,
            url: "/".to_string(),
        })
        .await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    mock_task.abort();
}

#[test]
fn history_timing_follows_the_recorded_turn_and_tool_boundaries() {
    let mut records = Vec::new();
    let mut push = |timestamp_ms, event| {
        records.push(TranscriptRecord {
            session_id: "time".into(),
            sequence: records.len() as u64 + 1,
            timestamp_ms,
            context_branch_id: None,
            event,
        })
    };
    let start =
        |turn_id| TranscriptEvent::TurnStarted(crate::event_store::TurnStartedEvent { turn_id });
    push(
        100,
        TranscriptEvent::UserMessage {
            content: "first".into(),
        },
    );
    push(200, start(1));
    push(
        400,
        TranscriptEvent::ToolCallStarted {
            call_id: "c1".into(),
            name: "fs__read".into(),
            args: json!({}),
        },
    );
    push(
        600,
        TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts: vec![crate::projection::protocol_frames::AssistantPart::ToolCall(
                HistoryToolCall {
                    call_id: "c1".into(),
                    name: "fs__read".into(),
                    arguments_json: "{}".into(),
                },
            )],
        }),
    );
    push(
        900,
        TranscriptEvent::ToolCallFinished {
            call_id: "c1".into(),
            name: "fs__read".into(),
            ok: true,
            output: crate::event_store::ToolResult::ok("fs__read", json!({})),
        },
    );
    push(
        1400,
        TranscriptEvent::AssistantMessage {
            content: "done".into(),
        },
    );
    push(
        1500,
        TranscriptEvent::TurnFinalized(crate::event_store::TurnFinalizedEvent {
            turn_id: 1,
            outcome: "completed".into(),
            waiting_ms: Some(100),
            tool_call_count: 1,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
        }),
    );
    push(
        2000,
        TranscriptEvent::UserMessage {
            content: "second".into(),
        },
    );
    push(2100, start(2));
    push(
        2300,
        TranscriptEvent::TurnInterrupted {
            turn_id: Some(2),
            waiting_ms: Some(0),
            failed: true,
        },
    );
    push(3000, start(3));
    push(
        3300,
        TranscriptEvent::ToolCallStarted {
            call_id: "c1".into(),
            name: "fs__read".into(),
            args: json!({}),
        },
    );
    push(
        3_603_300,
        TranscriptEvent::ToolCallCancelled {
            call_id: "c1".into(),
            name: "fs__read".into(),
        },
    );
    push(
        3_603_300,
        TranscriptEvent::TurnInterrupted {
            turn_id: Some(3),
            waiting_ms: None,
            failed: false,
        },
    );
    let messages = project_history_messages(&records);
    assert_eq!(messages.len(), 5);
    assert_eq!(messages[4].tools[0].status, "cancelled");
    assert_eq!(messages[4].tools[0].finished_at_ms, None);
    assert!(messages[4].turn_timing.is_none());
    let end = messages[4].turn_end.as_ref().unwrap();
    assert_eq!(end.outcome, TurnOutcome::Interrupted);
    assert!(end.recovered);
    assert!(!messages[3].turn_end.as_ref().unwrap().recovered);
    assert!(!messages[2].turn_end.as_ref().unwrap().recovered);
    assert!(messages[0].turn_timing.is_none());
    assert_eq!(messages[1].tools[0].status, "success");
    assert_eq!(messages[1].tools[0].started_at_ms, Some(400));
    assert_eq!(messages[1].tools[0].finished_at_ms, Some(900));
    assert_eq!(messages[1].turn_timing, messages[2].turn_timing);
    let first = messages[2].turn_timing.unwrap();
    assert_eq!(
        (first.started_at_ms, first.finished_at_ms, first.waiting_ms),
        (200, Some(1500), 100)
    );
    let second = messages[3].turn_timing.unwrap();
    assert_eq!(second.outcome, Some(TurnOutcome::Failed));
    assert_eq!(second.elapsed_ms(0), 200);
}

#[test]
fn history_groups_incoming_messages_with_their_own_interrupted_reply() {
    use crate::projection::user_content::UserMessageContent;
    let records = [
        TranscriptEvent::UserMessage {
            content: UserMessageContent::from_agent("from peer".into()),
        },
        TranscriptEvent::TurnStarted(crate::event_store::TurnStartedEvent { turn_id: 1 }),
        TranscriptEvent::AssistantMessage {
            content: "progress".into(),
        },
        TranscriptEvent::AssistantMessage {
            content: "partial".into(),
        },
        TranscriptEvent::TurnInterrupted {
            turn_id: Some(1),
            waiting_ms: Some(0),
            failed: false,
        },
        TranscriptEvent::UserMessage {
            content: UserMessageContent::from_agent("next message".into()),
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(i, event)| TranscriptRecord {
        session_id: "peer".into(),
        sequence: i as u64 + 1,
        timestamp_ms: i as u128 + 1,
        context_branch_id: None,
        event,
    })
    .collect::<Vec<_>>();
    let rows = project_history_messages(&records);
    assert_eq!(rows[0].turn_timing, rows[2].turn_timing);
    let end = rows[2].turn_end.as_ref().unwrap();
    assert!(!end.recovered);
    assert_eq!(rows[0].turn_end.as_ref().unwrap().id, end.id);
    assert!(rows[3].turn_end.is_none());
    assert_eq!(
        rows[2].turn_timing.unwrap().outcome,
        Some(TurnOutcome::Interrupted)
    );
    assert!(rows[3].turn_timing.is_none());
    let history = serde_json::to_value(rows).unwrap();
    assert_eq!(history[1]["turn_row"]["kind"], "process");
    assert_eq!(history[2]["turn_row"]["kind"], "answer");
}

#[test]
fn history_groups_background_results_only_with_the_receiving_turn() {
    let completion = |run: &str| TranscriptEvent::SubagentResult {
        run_id: run.into(),
        parent_session_id: "parent".into(),
        parent_run_id: "root".into(),
        child_session_id: "child".into(),
        agent_name: "explorer".into(),
        status: "completed".into(),
        summary: run.into(),
        background: true,
        structured_result: None,
    };
    let records = [
        completion("before"),
        TranscriptEvent::TurnStarted(crate::event_store::TurnStartedEvent { turn_id: 1 }),
        completion("during"),
        TranscriptEvent::AssistantMessage {
            content: "done".into(),
        },
        TranscriptEvent::TurnFinalized(crate::event_store::TurnFinalizedEvent {
            turn_id: 1,
            outcome: "completed".into(),
            tool_call_count: 0,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
            waiting_ms: None,
        }),
        completion("after"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, event)| TranscriptRecord {
        session_id: "parent".into(),
        sequence: i as u64 + 1,
        timestamp_ms: i as u128 + 1,
        context_branch_id: None,
        event,
    })
    .collect::<Vec<_>>();
    let rows = project_history_messages(&records);
    assert!(rows[0].turn_end.is_none() && rows[3].turn_end.is_none());
    assert_eq!(
        rows[1].turn_end.as_ref().unwrap().id,
        rows[2].turn_end.as_ref().unwrap().id
    );
    let history = serde_json::to_value(rows).unwrap();
    assert_eq!(history[1]["turn_row"]["kind"], "process");
    assert_eq!(history[2]["turn_row"]["kind"], "answer");
}

#[test]
fn history_projection_combines_assistant_turns_and_tools() {
    use crate::projection::protocol_frames::AssistantPart;
    let mut records = vec![
        TranscriptRecord {
            session_id: "s1".to_string(),
            sequence: 1,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: UserMessageContent::from("hi"),
            },
        },
        TranscriptRecord {
            session_id: "s1".to_string(),
            sequence: 2,
            timestamp_ms: 200,
            context_branch_id: None,
            event: TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                parts: vec![
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        item_id: None,
                        text: "thinking".to_string(),
                        replay: None,
                        progress_update: false,
                    },
                    crate::projection::protocol_frames::AssistantPart::Text {
                        text: "checking".to_string(),
                    },
                    crate::projection::protocol_frames::AssistantPart::ToolCall(HistoryToolCall {
                        call_id: "c1".to_string(),
                        name: "fs__read".to_string(),
                        arguments_json: r#"{"path":"Cargo.toml"}"#.to_string(),
                    }),
                ],
            }),
        },
        TranscriptRecord {
            session_id: "s1".to_string(),
            sequence: 3,
            timestamp_ms: 300,
            context_branch_id: None,
            event: TranscriptEvent::ToolCallFinished {
                call_id: "c1".to_string(),
                name: "fs__read".to_string(),
                ok: true,
                output: crate::event_store::ToolResult::ok("fs__read", json!({ "text": "ok" })),
            },
        },
    ];
    let projected = project_history_messages(&records);
    assert_eq!(projected.len(), 2);
    assert_eq!(projected[0].role, "user");
    assert_eq!(projected[0].text, "hi");
    assert_eq!(projected[1].role, "assistant");
    assert_eq!(projected[1].reasoning.as_deref(), Some("thinking"));
    assert_eq!(projected[1].tools.len(), 1);
    assert_eq!(projected[1].tools[0].status, "success");
    assert!(projected[1].tools[0].output.is_some());
    let serialized = serde_json::to_value(&projected[0]).unwrap();
    assert_eq!(serialized["attachments"], json!([]));
    assert_eq!(serialized["tools"], json!([]));
    assert!(projected[1].turn_row.is_none());

    records.push(TranscriptRecord {
        sequence: 4,
        event: TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts: vec![
                AssistantPart::MessageBoundary {
                    item_id: "m1".into(),
                    phase: Some("commentary".into()),
                },
                AssistantPart::Text {
                    text: "Reading.".into(),
                },
                AssistantPart::HostedTool(Box::new(
                    crate::projection::protocol_frames::HostedToolCall {
                        call_id: "ws-1".into(),
                        name: "web_search".into(),
                        arguments: json!({"type":"open_page","url":"https://example.com/source"}),
                        status: "failed".into(),
                        producer: crate::model::ReplayProducer {
                            scope: crate::model::ReplayScope::Profile,
                            protocol_id: crate::model::ProtocolId::new("replay-producer").unwrap(),
                            profile_identity: None,
                            route_identity: None,
                        },
                    },
                )),
                AssistantPart::MessageBoundary {
                    item_id: "m2".into(),
                    phase: Some("final_answer".into()),
                },
                AssistantPart::Text {
                    text: "Done.".into(),
                },
            ],
        }),
        ..records[0].clone()
    });
    records.push(TranscriptRecord {
        sequence: 5,
        event: TranscriptEvent::TurnFinalized(crate::event_store::TurnFinalizedEvent {
            turn_id: 1,
            outcome: "completed".into(),
            tool_call_count: 1,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
            waiting_ms: None,
        }),
        ..records[0].clone()
    });
    let history = serde_json::to_value(project_history_messages(&records)).unwrap();
    assert_eq!(history[1]["turn_row"]["kind"], "process");
    assert_eq!(history[2]["turn_row"]["text"], "Done.");
    assert_eq!(history[2]["text"], "Reading.Done.");
    let tool = &history[2]["tools"][0];
    assert_eq!(tool["call_id"], "ws-1");
    assert_eq!(tool["status"], "failure");
    let args: Value = serde_json::from_str(tool["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args["url"], "https://example.com/source");
    let output: Value = serde_json::from_str(tool["output"].as_str().unwrap()).unwrap();
    assert_eq!(output["data"]["status"], "failed");
    assert!(!history.to_string().contains("replay-producer"));

    let peer = |name: &str| {
        AssistantPart::ToolCall(HistoryToolCall {
            call_id: name.into(),
            name: name.into(),
            arguments_json: "{}".into(),
        })
    };
    let TranscriptEvent::AssistantTurn(reply) = &mut records[3].event else {
        unreachable!()
    };
    reply.parts.push(peer("peer__discover"));
    records[4].sequence = 6;
    records.insert(
        4,
        TranscriptRecord {
            sequence: 5,
            event: TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                parts: vec![peer("peer__send")],
            }),
            ..records[0].clone()
        },
    );
    let history = serde_json::to_value(project_history_messages(&records)).unwrap();
    assert_eq!(history[2]["turn_row"]["text"], "Done.");
    assert_eq!(history[3]["turn_row"]["kind"], "process");

    records.remove(3);
    assert!(
        project_history_messages(&records)
            .iter()
            .all(|message| message.turn_row.is_none())
    );
}

#[cfg(letcode_embedded_web)]
#[tokio::test]
async fn embedded_web_serves_index_and_spa_fallback() {
    let tmp = TempDir::new().unwrap();
    let sessions_dir = tmp.path().join("sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let workspace_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();

    let auth = Arc::new(AuthManager::new(Some("tok".to_string()), Vec::new()).unwrap());
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let (_engine, bridge, _events) = test_bridge(
        &sessions_dir,
        ServerInitialState {
            workspace_dir: workspace_dir.clone(),
            session_id: "s-web".to_string(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            reasoning_effort: None,
            permission_mode: "default".to_string(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: Vec::new(),
        },
        push.clone(),
    );
    let router = build_router(AppState {
        auth,
        sessions: WebSessions::from_single(bridge),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: tmp.path().join("letcode.toml"),
        web_enabled: true,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let root = client.get(format!("http://{addr}/")).send().await.unwrap();
    assert_eq!(root.status(), StatusCode::OK);
    let content_type = root
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(content_type.contains("text/html"));
    let html = root.text().await.unwrap();
    assert!(html.contains("<div id=\"root\">"));

    let pair = client
        .get(format!("http://{addr}/pair?code=abc"))
        .send()
        .await
        .unwrap();
    assert_eq!(pair.status(), StatusCode::OK);
    assert!(pair.text().await.unwrap().contains("<div id=\"root\">"));

    let manifest = client
        .get(format!("http://{addr}/manifest.webmanifest"))
        .send()
        .await
        .unwrap();
    assert_eq!(manifest.status(), StatusCode::OK);

    task.abort();
}

#[tokio::test]
async fn engine_exit_ends_detail_subscription_and_removes_the_active_session() {
    let tmp = TempDir::new().unwrap();
    let (_engine, bridge, event_tx) = test_bridge(
        &tmp.path().join("sessions"),
        ServerInitialState {
            workspace_dir: tmp.path().to_path_buf(),
            session_id: "stopped".into(),
            session_title: None,
            model_id: "openai/gpt-5".into(),
            model_label: "GPT-5".into(),
            reasoning_effort: None,
            permission_mode: "default".into(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: Vec::new(),
        },
        Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap()),
    );
    let sessions = WebSessions::from_single(bridge.clone());
    let mut closed = bridge.subscribe_shutdown();
    let manager = sessions.manager.clone();
    let mut changes = tokio::task::spawn_blocking(move || manager.subscribe_list())
        .await
        .unwrap()
        .unwrap()
        .changes;
    let (_, _, _, mut events) = bridge.replay_and_subscribe(None, None);
    event_tx
        .send(SessionTransportEvent::Error(
            crate::session::ErrorEvent::new("request failed"),
        ))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        assert_eq!(events.recv().await.unwrap().event_type, "error");
        assert!(sessions.bridge_for(Some("stopped")).is_ok());
        let handle = sessions.manager.get("stopped").unwrap();
        sessions.manager.close(&handle).unwrap();
        closed.wait_for(|&stopped| stopped).await.unwrap();
        assert!(matches!(changes.recv().await.unwrap(),
            crate::session::SessionListUpdate::Inactive { session_id, deleted: false } if session_id == "stopped"
        ));
        assert!(sessions.bridge_for(Some("stopped")).is_err());
        sessions.join().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_disconnected_request_leaves_the_opening_session_under_web_management() {
    let tmp = TempDir::new().unwrap();
    let manager = test_manager(tmp.path(), &tmp.path().join("sessions"));
    let projection = SessionEngineProjection {
        session_id: "initial".into(),
        ..Default::default()
    };
    let initial = ServerInitialState::for_session(
        tmp.path().into(),
        vec![],
        projection.clone(),
        vec![],
        None,
    );
    let (engine, _controls, _events) = SessionEngine::new_managed(manager.clone(), projection);
    let started = Arc::new(tokio::sync::Notify::new());
    let ready = started.clone();
    let (release, waiting) = std::sync::mpsc::channel();
    let waiting = std::sync::Mutex::new(waiting);
    let factory_manager = manager.clone();
    let (opened, mut instances) = mpsc::unbounded_channel();
    let factory: SessionFactory = Arc::new(move |launch| {
        let SessionLaunch::Resume(session_id) = launch else {
            panic!("expected a resume")
        };
        let projection = SessionEngineProjection {
            session_id: session_id.clone(),
            ..Default::default()
        };
        let (engine, controls, events) =
            SessionEngine::new_managed(factory_manager.clone(), projection.clone());
        let id = factory_manager
            .get(&session_id)
            .unwrap()
            .instance_id()
            .to_string();
        opened.send((id, controls, events)).unwrap();
        ready.notify_one();
        waiting
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))?;
        Ok(StartedSession {
            engine,
            projection,
            reasoning_effort: None,
            restored: None,
            models: vec![],
        })
    });
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let sessions = WebSessions::new(engine, initial, push, Some(factory));
    let caller = sessions.clone();
    let request = tokio::spawn(async move { caller.open_session("target".into()).await });
    started.notified().await;
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    let (id, mut controls, _events) = instances.recv().await.unwrap();
    release.send(()).unwrap();
    let resumed = sessions
        .open_session("target".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.instance_id, id);
    assert!(instances.is_empty());
    sessions.shutdown();
    sessions.join().await;
    assert!(matches!(
        controls.try_recv(),
        Ok(SessionEngineControl::Shutdown)
    ));
    assert!(manager.get("target").is_none());
}

#[tokio::test]
async fn graceful_shutdown_closes_active_sse_and_bridge_promptly() {
    let tmp = TempDir::new().expect("temp dir");
    let sessions_dir = tmp.path().join("sessions");
    let workspace_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    std::fs::create_dir_all(&workspace_dir).unwrap();

    let token = "shutdown-test-token".to_string();
    let auth = Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap());
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let (mut engine, bridge, _leaked_event_tx) = test_bridge(
        &sessions_dir,
        ServerInitialState {
            workspace_dir: workspace_dir.clone(),
            session_id: "sess-shutdown".to_string(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            reasoning_effort: None,
            permission_mode: "default".to_string(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: Vec::new(),
        },
        push.clone(),
    );
    let sessions = WebSessions::from_single(bridge.clone());
    let router = build_router(AppState {
        auth,
        sessions: sessions.clone(),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: tmp.path().join("letcode.toml"),
        web_enabled: false,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_task = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
            sessions.shutdown();
        })
        .await
        .unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let sse_resp = client
        .get(format!("http://{addr}/v1/events"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse_stream = sse_resp.bytes_stream();
    let first_chunk = tokio::time::timeout(Duration::from_secs(2), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        std::str::from_utf8(&first_chunk)
            .unwrap()
            .contains("event: session_list")
    );

    let _ = shutdown_tx.send(());

    tokio::time::timeout(Duration::from_secs(2), server_task)
        .await
        .expect("server should finish graceful shutdown promptly with active SSE")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), bridge.join())
        .await
        .expect("bridge event loop should exit promptly even while event_tx clone exists");
    assert!(matches!(
        engine.try_recv_control().unwrap(),
        SessionEngineControl::Shutdown
    ));
}

#[tokio::test]
async fn prompt_submission_projects_idle_immediately_and_queues_while_running() {
    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let bridge = &harness.bridge;
    let event_tx = &harness.event_tx;
    let (_, _, _, mut rx) = bridge.replay_and_subscribe(None, None);
    let mut next = async |kind: &str| {
        let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.event_type, kind);
        event.payload.clone()
    };

    bridge
        .submit_prompt("sub-1".to_string(), UserMessageContent::from("hello"), None)
        .unwrap();
    assert_eq!(next("user_message").await["submission_id"], "sub-1");
    assert_eq!(
        next("queue_changed").await["pending_queue"],
        json!([{"kind":"prompt", "submission_id":"sub-1"}])
    );
    assert!(bridge.snapshot().queued_prompts.is_empty());

    let sub1 = crate::projection::user_content::UserMessageSubmission::new(
        "sub-1",
        UserMessageContent::from("hello"),
    );
    event_tx
        .send(SessionTransportEvent::QueuedPromptAccepted {
            prompt: sub1.clone(),
        })
        .unwrap();
    event_tx.send(SessionTransportEvent::TurnStarted).unwrap();
    event_tx
        .send(SessionTransportEvent::UserMessage(
            crate::session::UserMessageEvent::from_submission(sub1),
        ))
        .unwrap();

    assert_eq!(next("queue_changed").await["pending_queue"], json!([]));
    next("turn_started").await;
    assert!(bridge.snapshot().queued_prompts.is_empty());

    let mut content = UserMessageContent::default().with_selected_skills(vec!["review".into()]);
    content.skill_material.push(UserSkillMaterial {
        name: "review".into(),
        content: Some("private body".into()),
    });
    bridge
        .submit_prompt(
            "sub-2".to_string(),
            content.clone(),
            Some(HistorySkills {
                entry_id: "entry-2".into(),
                names: vec!["review".into()],
            }),
        )
        .unwrap();
    let queued = next("queued_prompt_accepted").await;
    assert_eq!(queued["submission_id"], "sub-2");
    assert_eq!(bridge.snapshot().queued_prompts.len(), 1);
    assert_eq!(queued["selected_skills"], json!(["review"]));
    assert_eq!(
        queued["history_skills"],
        json!({"entry_id":"entry-2","names":["review"]})
    );
    assert!(!queued.to_string().contains("private body"));
    assert_eq!(
        next("queue_changed").await["pending_queue"],
        json!([{"kind":"prompt","submission_id":"sub-2"}])
    );

    let sub2 = crate::projection::user_content::UserMessageSubmission::new("sub-2", content);
    event_tx
        .send(SessionTransportEvent::QueuedPromptAccepted {
            prompt: sub2.clone(),
        })
        .unwrap();
    event_tx
        .send(SessionTransportEvent::UserMessage(
            crate::session::UserMessageEvent::from_submission(sub2),
        ))
        .unwrap();

    let accepted = next("user_message").await;
    assert_eq!(accepted["submission_id"], "sub-2");
    assert_eq!(accepted["selected_skills"], json!(["review"]));
    assert!(!accepted.to_string().contains("private body"));
    assert!(bridge.snapshot().queued_prompts.is_empty());
    assert_eq!(next("queue_changed").await["pending_queue"], json!([]));

    bridge.shutdown();
    bridge.join().await;
}

#[tokio::test]
async fn prompt_withdrawal_waits_for_the_sessions_decision() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let url = h.instance_url("/v1/prompts/queued?session_id=sess-test-1");
    for removed in [true, false] {
        let response = client.delete(&url).bearer_auth(&h.token).send();
        let decide = async {
            let SessionEngineControl::Command(SessionEngineCommand::CancelQueuedPrompt(request)) =
                h.engine.recv_control().await.unwrap()
            else {
                panic!("expected withdrawal")
            };
            assert_eq!(request.submission_id, "queued");
            let answer = if removed {
                h.event_tx
                    .send(SessionTransportEvent::PromptCancelled {
                        submission_id: request.submission_id,
                    })
                    .unwrap();
                Ok(())
            } else {
                Err(anyhow::anyhow!("Prompt 'queued' is no longer queued"))
            };
            request.reply.unwrap().send(answer).unwrap();
        };
        let (response, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(response, decide)
        })
        .await
        .unwrap();
        let response = response.unwrap();
        if removed {
            assert_eq!(response.status(), StatusCode::ACCEPTED);
        } else {
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = response.json::<Value>().await.unwrap();
            assert_eq!(
                body["error"]["message"],
                "Prompt 'queued' is no longer queued"
            );
        }
    }
}

#[tokio::test]
async fn pending_settings_keep_their_order_around_a_queued_prompt_in_the_snapshot() {
    let harness = TestHarness::start(Vec::new(), false, 5).await;
    let bridge = &harness.bridge;
    let (_, _, _, mut rx) = bridge.replay_and_subscribe(None, None);
    let mut next = async |kind: &str| {
        let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.event_type, kind);
        event.payload.clone()
    };
    let set_permission = |mode| {
        bridge
            .update_settings(serde_json::from_value(json!({"permission_mode": mode})).unwrap())
            .unwrap();
    };
    set_permission("safe");
    next("queue_changed").await;
    bridge
        .submit_prompt("queued".into(), UserMessageContent::from("later"), None)
        .unwrap();
    set_permission("auto");

    assert_eq!(
        next("queued_prompt_accepted").await["submission_id"],
        "queued"
    );
    next("queue_changed").await;
    let queue = json!([
        {"kind": "setting", "setting": {"permission_mode": "safe"}},
        {"kind": "prompt", "submission_id": "queued"},
        {"kind": "setting", "setting": {"permission_mode": "auto"}},
    ]);
    assert_eq!(next("queue_changed").await["pending_queue"], queue);
    let snapshot = serde_json::to_value(bridge.snapshot()).unwrap();
    assert_eq!(snapshot["pending_queue"], queue);
    assert_eq!(snapshot["settings"]["permission_mode"], "default");
    assert_eq!(snapshot["queued_prompts"][0]["text"], "later");

    harness
        .event_tx
        .send(SessionTransportEvent::PromptCancelled {
            submission_id: "queued".into(),
        })
        .unwrap();
    next("prompt_cancelled").await;
    assert_eq!(
        next("queue_changed").await["pending_queue"],
        json!([queue[0], queue[2]])
    );
    assert!(bridge.snapshot().queued_prompts.is_empty());

    use crate::session::{SessionQueueItem, SessionSetting};
    let peer = crate::tool::peer::PeerAddress {
        session_id: "source".into(),
        instance_id: "private-instance".into(),
        generation: 7,
    };
    harness
        .event_tx
        .send(SessionTransportEvent::QueueChanged(Arc::new(vec![
            SessionQueueItem::Peer(Arc::new(crate::session::peer::PeerMessage {
                from: peer.clone(),
                to: crate::tool::peer::PeerAddress {
                    session_id: "sess-test-1".into(),
                    ..peer
                },
                message: "private text".into(),
            })),
            SessionQueueItem::Configuration,
            SessionQueueItem::Setting(Arc::new(SessionSetting::SetFastMode(None))),
        ])))
        .unwrap();
    assert_eq!(
        next("queue_changed").await["pending_queue"],
        json!([
            {"kind":"peer", "from_session_id":"source"},
            {"kind":"configuration"},
            {"kind":"setting", "setting":{"fast_mode":null}},
        ])
    );
}

#[tokio::test]
async fn projected_user_message_with_stable_id_is_echoed() {
    let tmp = TempDir::new().expect("temp dir");
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let (_engine, bridge, event_tx) = test_bridge(
        &tmp.path().join("sessions"),
        ServerInitialState {
            workspace_dir: tmp.path().to_path_buf(),
            session_id: "sess-echo".to_string(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            reasoning_effort: None,
            permission_mode: "default".to_string(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: Vec::new(),
        },
        push,
    );
    let (_, _, _, mut rx) = bridge.replay_and_subscribe(None, None);
    bridge
        .submit_prompt(
            "sub-echo".to_string(),
            UserMessageContent::from("hello"),
            None,
        )
        .unwrap();
    let projected = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(projected.payload["message_id"], Value::Null);

    let submission = crate::projection::user_content::UserMessageSubmission::new(
        "sub-echo",
        UserMessageContent::from("hello"),
    );
    let mut recorded = crate::session::UserMessageEvent::from_submission(submission);
    recorded.message_id = Some("seq-1".to_string());
    event_tx
        .send(SessionTransportEvent::UserMessage(recorded))
        .unwrap();
    assert_eq!(rx.recv().await.unwrap().event_type, "queue_changed");
    let echoed = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(echoed.event_type, "user_message");
    assert_eq!(echoed.payload["message_id"], "seq-1");

    bridge.shutdown();
    bridge.join().await;
}

#[tokio::test]
async fn selecting_history_returns_the_committed_draft_with_fresh_attachment_tickets() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let instance_id = h.bridge.snapshot().instance_id;
    let select = |session_id: &str, entry_id: &str| {
        client
            .post(format!(
                "{}/v1/sessions/{session_id}/history/select?instance_id={instance_id}",
                h.base_url
            ))
            .bearer_auth(&h.token)
            .json(&json!({"entry_id": entry_id}))
            .send()
    };
    let unavailable = select("other", "entry-1").await.unwrap();
    assert_eq!(unavailable.status(), StatusCode::NOT_FOUND);
    assert!(h.engine.try_recv_control().is_err());

    let image = crate::projection::user_content::UserAttachment::from_bytes(
        "shot.png",
        "image/png",
        b"image bytes",
    );
    let mut content = UserMessageContent::new("original", vec![image.clone()])
        .with_selected_skills(vec!["review".into()]);
    content.skill_material = vec![UserSkillMaterial {
        name: "review".into(),
        content: Some("saved review".into()),
    }];
    let mut broken = image.clone();
    broken.data_url = "invalid".into();
    let records = [
        TranscriptEvent::UserMessage {
            content: content.clone(),
        },
        TranscriptEvent::AssistantMessage {
            content: "answer".into(),
        },
        TranscriptEvent::UserMessage {
            content: UserMessageContent::new("broken", vec![broken]),
        },
    ];
    let journal = records
        .into_iter()
        .enumerate()
        .map(|(index, event)| {
            serde_json::to_string(&TranscriptRecord {
                session_id: "sess-test-1".into(),
                sequence: index as u64 + 1,
                timestamp_ms: 100,
                context_branch_id: None,
                event,
            })
            .unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(h._tmp.path().join("sessions/sess-test-1.jsonl"), journal).unwrap();
    let failed = tokio::time::timeout(Duration::from_secs(3), select("sess-test-1", "entry-3"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(h.engine.try_recv_control().is_err());
    let mut draft = Value::Null;
    for (entry, result) in [("entry-2", None), ("entry-1", Some(content.clone()))] {
        let response = tokio::spawn(select("sess-test-1", entry));
        let command = tokio::time::timeout(Duration::from_secs(3), h.engine.recv_control())
            .await
            .unwrap()
            .unwrap();
        let SessionEngineControl::Command(SessionEngineCommand::SelectHistoryEntry {
            session_id,
            entry_id,
            reply,
        }) = command
        else {
            panic!("expected a history selection");
        };
        assert_eq!(session_id, "sess-test-1");
        assert_eq!(entry_id, entry);
        assert!(!response.is_finished());
        reply.send(Ok(result)).unwrap();
        let response = response.await.unwrap().unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["session_id"], session_id);
        if entry == "entry-2" {
            assert_eq!(body["draft"], Value::Null);
        } else {
            draft = body["draft"].clone();
        }
    }
    assert_eq!(draft["text"], content.text);
    assert_eq!(draft["selected_skills"], json!(["review"]));
    assert!(draft.get("skill_material").is_none());
    let attachment = &draft["attachments"][0];
    let ticket = attachment["attachment_id"].as_str().unwrap();
    assert_ne!(ticket, image.id);
    assert_eq!(attachment["label"], image.label);
    assert_eq!(attachment["mime"], image.mime);
    assert_eq!(attachment["size_bytes"], b"image bytes".len());
    assert!(attachment.get("data_url").is_none());
    let prompt_url = h.instance_url("/v1/prompts");
    let submit = |submission_id: &str, entry: &str, names: &[&str]| {
        client
            .post(&prompt_url)
            .bearer_auth(&h.token)
            .json(&json!({
                "session_id": "sess-test-1",
                "submission_id": submission_id,
                "text": "edited",
                "selected_skills": ["review", "current"],
                "history_skills": {"entry_id": entry, "names": names},
                "skill_material": [{"name":"current", "content":"client supplied"}],
                "attachment_ids": [ticket],
            }))
            .send()
    };
    for (entry, names) in [("entry-2", ["review"]), ("entry-1", ["current"])] {
        assert_eq!(
            submit("draft", entry, &names).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert!(h.engine.try_recv_control().is_err());
    assert_eq!(
        submit("draft", "entry-1", &["review"])
            .await
            .unwrap()
            .status(),
        StatusCode::ACCEPTED
    );
    assert!(matches!(h.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(prompt)))
            if prompt.content.text == "edited"
                && prompt.content.attachments == content.attachments
                && prompt.content.selected_skills == ["review", "current"]
                && prompt.content.skill_material == content.skill_material));
    assert_eq!(
        submit("again", "entry-1", &["review"])
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn only_a_standalone_init_prompt_starts_the_project_interview() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    for (id, text, skills, expected) in [
        ("init", " /init ", vec![], crate::agent::init_message()),
        (
            "literal",
            "/init example",
            vec![],
            UserMessageContent::from("/init example"),
        ),
        (
            "skill",
            "/init",
            vec!["demo"],
            UserMessageContent::from("/init").with_selected_skills(vec!["demo".into()]),
        ),
    ] {
        let response = client
            .post(h.instance_url("/v1/prompts"))
            .bearer_auth(&h.token)
            .json(&json!({"session_id":"sess-test-1", "submission_id":id, "text":text, "selected_skills":skills}))
            .send().await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SubmitPrompt(submission),
        )) = h.engine.recv_control().await.unwrap()
        else {
            panic!("expected prompt submission");
        };
        assert_eq!(submission.content, expected);
    }
}

#[tokio::test]
async fn retry_message_navigates_to_parent_and_reuses_attachments_and_skills() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let image = crate::projection::user_content::UserAttachment::from_bytes(
        "shot",
        "image/png",
        b"image bytes",
    );
    let mut original = UserMessageContent::new("Original continuation", vec![image.clone()])
        .with_selected_skills(vec!["zh-tech-writing".to_string()]);
    original.skill_material = vec![UserSkillMaterial {
        name: "zh-tech-writing".into(),
        content: Some("saved guide".into()),
    }];
    let records = [
        TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: 1,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: "First prompt".into(),
            },
        },
        TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: 2,
            timestamp_ms: 200,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "First answer".into(),
            },
        },
        TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: 3,
            timestamp_ms: 300,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: original.clone(),
            },
        },
        TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: 4,
            timestamp_ms: 400,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: UserMessageContent::default().with_selected_skills(vec!["review".into()]),
            },
        },
    ];
    let messages = project_history_messages(&records);
    assert_eq!(messages[2].selected_skills, ["zh-tech-writing"]);
    assert_eq!(messages[3].selected_skills, ["review"]);
    assert!(
        !serde_json::to_string(&messages)
            .unwrap()
            .contains("saved guide")
    );
    let journal = records
        .iter()
        .map(|record| serde_json::to_string(record).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(h._tmp.path().join("sessions/sess-test-1.jsonl"), journal).unwrap();

    let non_user = client
        .post(h.instance_url("/v1/sessions/sess-test-1/messages/seq-2/retry"))
        .bearer_auth(&h.token)
        .json(&json!({ "submission_id": "retry-non-user", "text": "again" }))
        .send()
        .await
        .unwrap();
    assert_eq!(non_user.status(), StatusCode::BAD_REQUEST);
    assert!(h.engine.try_recv_control().is_err());

    let unknown = client
        .post(h.instance_url("/v1/sessions/sess-test-1/messages/seq-99/retry"))
        .bearer_auth(&h.token)
        .json(&json!({ "submission_id": "retry-unknown" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert!(h.engine.try_recv_control().is_err());

    let empty = client
        .post(h.instance_url("/v1/sessions/sess-test-1/messages/seq-1/retry"))
        .bearer_auth(&h.token)
        .json(&json!({ "submission_id": "retry-empty", "text": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
    assert!(h.engine.try_recv_control().is_err());

    let retried = client
        .post(h.instance_url("/v1/sessions/sess-test-1/messages/seq-3/retry"))
        .bearer_auth(&h.token)
        .json(&json!({ "submission_id": "retry-1", "text": "Second try" }))
        .send();
    let retried = tokio::spawn(retried);
    match h.engine.recv_control().await.unwrap() {
        SessionEngineControl::Command(SessionEngineCommand::SubmitPromptFromHistory {
            target_entry_id,
            prompt,
            reply: Some(reply),
        }) => {
            reply.send(Ok(())).unwrap();
            assert_eq!(target_entry_id, "entry-2");
            assert_eq!(prompt.id, "retry-1");
            assert_eq!(prompt.content.text, "Second try");
            assert_eq!(prompt.content.attachments, vec![image]);
            assert_eq!(prompt.content.selected_skills, vec!["zh-tech-writing"]);
            assert_eq!(prompt.content.skill_material, original.skill_material);
        }
        other => panic!("unexpected control: {other:?}"),
    }

    assert_eq!(
        retried.await.unwrap().unwrap().status(),
        StatusCode::ACCEPTED
    );

    let duplicate = client
        .post(h.instance_url("/v1/sessions/sess-test-1/messages/seq-3/retry"))
        .bearer_auth(&h.token)
        .json(&json!({ "submission_id": "retry-1", "text": "Second try" }))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::ACCEPTED);
    assert!(h.engine.try_recv_control().is_err());

    let skill = || {
        client
            .post(h.instance_url("/v1/sessions/sess-test-1/messages/seq-4/retry"))
            .bearer_auth(&h.token)
            .json(&json!({ "submission_id": "retry-skill" }))
            .send()
    };
    let request = skill();
    let retry = skill();
    for (index, request) in [request, retry].into_iter().enumerate() {
        let response = tokio::spawn(request);
        let SessionEngineControl::Command(SessionEngineCommand::SubmitPromptFromHistory {
            prompt,
            reply: Some(reply),
            ..
        }) = h.engine.recv_control().await.unwrap()
        else {
            panic!("expected history submission")
        };
        assert!(prompt.content.text.is_empty());
        assert_eq!(
            prompt.content.skill_material,
            [UserSkillMaterial {
                name: "review".into(),
                content: None
            }]
        );
        let status = if index == 0 {
            reply.send(Err(anyhow::anyhow!("session busy"))).unwrap();
            StatusCode::CONFLICT
        } else {
            reply.send(Ok(())).unwrap();
            StatusCode::ACCEPTED
        };
        assert_eq!(response.await.unwrap().unwrap().status(), status);
    }
}

#[tokio::test]
async fn settings_dispatch_fake_client_null_clearing_mcp_and_resumed_todos() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();

    let set_fake = client
        .patch(h.instance_url("/v1/settings?session_id=sess-test-1"))
        .bearer_auth(&h.token)
        .json(&json!({ "fake_client": "codex" }))
        .send()
        .await
        .unwrap();
    assert_eq!(set_fake.status(), StatusCode::ACCEPTED);
    assert!(matches!(
        h.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetFakeClient(Some(
                crate::model::fake::FakeClient::Codex
            ))
        ))
    ));

    let clear_both = client
        .patch(h.instance_url("/v1/settings?session_id=sess-test-1"))
        .bearer_auth(&h.token)
        .json(&json!({ "fake_client": null, "fast_mode": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(clear_both.status(), StatusCode::ACCEPTED);
    assert!(matches!(
        h.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetFastMode(None)
        ))
    ));
    assert!(matches!(
        h.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SetFakeClient(None)
        ))
    ));

    let toggle_mcp = client
        .patch(h.instance_url("/v1/settings?session_id=sess-test-1"))
        .bearer_auth(&h.token)
        .json(&json!({ "toggle_mcp_server": "docs" }))
        .send()
        .await
        .unwrap();
    assert_eq!(toggle_mcp.status(), StatusCode::ACCEPTED);
    assert!(matches!(
        h.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::ToggleMcpServer(name))) if name == "docs"
    ));

    h.event_tx
        .send(SessionTransportEvent::ModelChanged {
            fast_mode_tier: None,
            model_id: "test/no-reasoning".into(),
            reasoning_effort: None,
        })
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::FakeClientChanged {
            client: Some(crate::model::fake::FakeClient::Anthropic),
        })
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::McpToolsDiscovered(vec![
            crate::tool::mcp::McpServerCatalogEntry {
                name: "docs".to_string(),
                enabled: true,
                status: crate::tool::mcp::McpServerStatus::online_for_test(3),
            },
        ]))
        .unwrap();
    let instance_id = h.bridge.snapshot().instance_id;
    h.event_tx
        .send(SessionTransportEvent::SessionResumed {
            session_id: "sess-resumed".to_string(),
            source: crate::session::SessionResumeSource::Current {
                draft: Some("local draft only".into()),
            },
            branch_id: "main".to_string(),
            records: vec![
                TranscriptRecord {
                    session_id: "sess-resumed".to_string(),
                    sequence: 1,
                    timestamp_ms: 100,
                    context_branch_id: None,
                    event: TranscriptEvent::TodoSnapshot {
                        items: vec![crate::agent::TodoItem {
                            id: "t1".to_string(),
                            content: "Wire todo panel".to_string(),
                            status: crate::projection::workflow_state::TodoStatus::InProgress,
                        }],
                    },
                },
                TranscriptRecord {
                    session_id: "sess-resumed".into(),
                    sequence: 2,
                    timestamp_ms: 200,
                    context_branch_id: None,
                    event: TranscriptEvent::UserMessage {
                        content: "Earlier prompt".into(),
                    },
                },
            ],
            model_id: None,
            expert_models: indexmap::IndexMap::new(),
            token_usage: None,
            messages: Vec::new(),
            runtime_context: {
                let projected = crate::projection::project_runtime_restore_snapshot(
                    "sess-resumed".to_string(),
                    Vec::new(),
                    crate::projection::SessionContextCursor {
                        branch_id: Some(crate::event_store::ROOT_CONTEXT_BRANCH_ID.into()),
                        leaf_sequence: None,
                    },
                    &[],
                )
                .unwrap();
                crate::projection::runtime_context::RuntimeActiveContext::try_from(
                    &projected.snapshot,
                )
                .unwrap()
            },
        })
        .unwrap();

    tokio::time::sleep(Duration::from_millis(60)).await;
    let state: Value = client
        .get(format!("{}/v1/state", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["settings"]["model_id"], "test/no-reasoning");
    assert!(state["settings"]["reasoning_effort"].is_null());
    assert_eq!(state["settings"]["fake_client"], "anthropic");
    assert_eq!(state["settings"]["mcp_servers"][0]["name"], "docs");
    assert_eq!(state["settings"]["mcp_servers"][0]["tool_count"], 3);
    assert_eq!(state["todos"][0]["content"], "Wire todo panel");
    assert_eq!(state["todos"][0]["status"], "in_progress");
    let mut stream = client
        .get(h.instance_url("/v1/events?session_id=sess-resumed&after_seq=0"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .bytes_stream();
    let envelope = tokio::time::timeout(Duration::from_secs(2), async {
        let mut data = String::new();
        loop {
            data.push_str(&String::from_utf8_lossy(
                &stream.next().await.unwrap().unwrap(),
            ));
            if let Some(envelope) = data
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter_map(|json| serde_json::from_str::<Value>(json).ok())
                .find(|envelope| envelope["type"] == "session_switched")
            {
                break envelope;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        envelope["payload"]["snapshot"]["latest_seq"],
        envelope["seq"]
    );
    assert_eq!(envelope["instance_id"], instance_id);
    assert_eq!(envelope["payload"]["snapshot"]["instance_id"], instance_id);
    assert_eq!(envelope["payload"]["snapshot"]["todos"], state["todos"]);
    assert_eq!(envelope["payload"]["messages"][0]["id"], "seq-2");
    assert_eq!(envelope["payload"]["messages"][0]["text"], "Earlier prompt");
    assert_eq!(envelope["payload"]["next_before"], Value::Null);
    assert!(!envelope.to_string().contains("local draft only"));
}

#[tokio::test]
async fn active_turn_preserves_interleaved_reasoning_text_and_tools_order() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();

    h.event_tx.send(SessionTransportEvent::TurnStarted).unwrap();
    h.event_tx
        .send(SessionTransportEvent::ReasoningDelta(
            crate::session::ReasoningDeltaEvent::new("r1", "think "),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new(""),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::ReasoningDelta(
            crate::session::ReasoningDeltaEvent::new("r1", "1"),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::ReasoningDone(
            crate::session::ReasoningDoneEvent::new("r1", "think 1"),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("first text"),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::ToolStarted(
            crate::session::ToolStartedEvent {
                call_id: "c1".to_string(),
                name: "shell__exec".to_string(),
                summary: "run ls".to_string(),
                arguments: Some(r#"{"command":"ls","title":"列出文件"}"#.to_string()),
            },
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::ToolFinished(
            crate::session::ToolFinishedEvent {
                duration_ms: Some(1),
                call_id: "c1".to_string(),
                name: "shell__exec".to_string(),
                summary: "ok".to_string(),
                outcome: crate::session::ToolOutcome::Success,
                output: Some("Cargo.toml".to_string()),
            },
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::AssistantPersisted {
            sequence: 41,
            last_message: None,
        })
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::UserShellStarted {
            id: "user-shell".into(),
            session_id: "sess-test-1".into(),
            command: "printf ok".into(),
            sequence: 42,
        })
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::ReasoningDelta(
            crate::session::ReasoningDeltaEvent::new("r2", "think 2"),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::ReasoningDone(
            crate::session::ReasoningDoneEvent::new("r2", "think 2"),
        ))
        .unwrap();
    h.event_tx
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("final answer"),
        ))
        .unwrap();

    tokio::time::sleep(Duration::from_millis(80)).await;
    let state: Value = client
        .get(format!("{}/v1/state", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let start = state["active_turn"]["timing"]["started_at_ms"]
        .as_u64()
        .unwrap();
    assert!(start > 0);
    let steps = state["active_turn"]["steps"].as_array().unwrap();
    let tool = &steps[0]["tools"][0];
    assert_eq!(tool["duration_ms"], 1);
    assert!(tool["started_at_ms"].as_u64().unwrap() >= start);
    assert!(tool["finished_at_ms"].as_u64().unwrap() >= tool["started_at_ms"].as_u64().unwrap());
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["reasoning"], "think 1");
    assert_eq!(steps[0]["reasoning_done"], true);
    assert_eq!(steps[0]["assistant_text"], "first text");
    assert_eq!(steps[0]["message_id"], "seq-41");
    assert_eq!(steps[0]["tools"][0]["call_id"], "c1");
    assert_eq!(steps[1]["reasoning"], "think 2");
    assert_eq!(steps[1]["reasoning_done"], true);
    assert_eq!(steps[1]["assistant_text"], "final answer");
    assert_eq!(steps[1]["tools"].as_array().unwrap().len(), 0);
    let shell = &state["shells"][0];
    assert_eq!(shell["sequence"], 42);
    let shell_event_seq = shell["event_seq"].as_u64().unwrap();
    assert!(steps[0]["event_seq"].as_u64().unwrap() < shell_event_seq);
    assert!(shell_event_seq < steps[1]["event_seq"].as_u64().unwrap());
}

#[tokio::test]
async fn history_tree_preserves_branches_and_messages_follow_checkout() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let events = [
        (
            None,
            TranscriptEvent::UserMessage {
                content: "First prompt".into(),
            },
        ),
        (
            None,
            TranscriptEvent::AssistantMessage {
                content: "First answer".into(),
            },
        ),
        (
            None,
            TranscriptEvent::UserMessage {
                content: "Original continuation".into(),
            },
        ),
        (
            None,
            TranscriptEvent::ContextBranchCreated {
                branch_id: "alternate".into(),
                parent_branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
                base_sequence: 2,
                label: None,
            },
        ),
        (
            None,
            TranscriptEvent::ContextCheckout {
                branch_id: "alternate".into(),
                leaf_sequence: 2,
            },
        ),
        (
            Some("alternate"),
            TranscriptEvent::UserMessage {
                content: "Alternate continuation".into(),
            },
        ),
        (
            Some("alternate"),
            TranscriptEvent::UserShellStarted {
                id: "shell-1".into(),
                command: "printf ok".into(),
            },
        ),
        (
            Some("alternate"),
            TranscriptEvent::UserShellFinished {
                id: "shell-1".into(),
                command: "printf ok".into(),
                result: Err("test shell failure".into()),
            },
        ),
    ];
    let journal = events
        .into_iter()
        .enumerate()
        .map(|(index, (branch, event))| {
            serde_json::to_string(&TranscriptRecord {
                session_id: "sess-test-1".into(),
                sequence: index as u64 + 1,
                timestamp_ms: 100,
                context_branch_id: branch.map(str::to_string),
                event,
            })
            .unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(h._tmp.path().join("sessions/sess-test-1.jsonl"), journal).unwrap();
    let response = client
        .get(format!("{}/v1/sessions/sess-test-1/history", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let history: Value = response.json().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(history["current_entry_id"], "entry-8");
    assert_eq!(history["entries"].as_array().unwrap().len(), 5);
    let shell = &history["entries"][4];
    assert_eq!(shell["id"], "entry-8");
    assert_eq!(shell["parent_id"], "entry-6");
    assert_eq!(shell["label"], "User shell: printf ok");
    assert_eq!(shell["navigable"], true);
    assert_eq!(shell["details"][0]["kind"], "shell");
    assert!(
        shell["details"][0]["output"]
            .as_str()
            .unwrap()
            .contains("test shell failure")
    );
    assert_eq!(history["entries"][2]["parent_id"], "entry-2");
    assert_eq!(history["entries"][3]["parent_id"], "entry-2");
    assert_eq!(history["entries"][3]["branch_id"], "alternate");
    let messages: Value = client
        .get(format!("{}/v1/sessions/current/messages", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let texts: Vec<_> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        ["First prompt", "First answer", "Alternate continuation"]
    );
    for busy in [true, false] {
        let response = client
            .post(h.instance_url("/v1/sessions/sess-test-1/navigate"))
            .bearer_auth(&h.token)
            .json(&json!({"target_entry_id":"entry-2"}))
            .send();
        let decide = async {
            let SessionEngineControl::Command(SessionEngineCommand::IdleRequest { command, reply }) =
                h.engine.recv_control().await.unwrap()
            else {
                panic!("expected history navigation")
            };
            assert!(
                matches!(command, crate::session::SessionCommand::NavigateHistory { target_entry_id } if target_entry_id == "entry-2")
            );
            reply
                .send(if busy {
                    Err(anyhow::anyhow!("Turn still running"))
                } else {
                    Ok(())
                })
                .unwrap();
        };
        let (response, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(response, decide)
        })
        .await
        .unwrap();
        assert_eq!(
            response.unwrap().status(),
            if busy {
                StatusCode::CONFLICT
            } else {
                StatusCode::ACCEPTED
            }
        );
    }
    let response = client
        .post(h.instance_url("/v1/sessions/other-session/navigate"))
        .bearer_auth(&h.token)
        .json(&json!({"target_entry_id":"entry-2"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(h.engine.try_recv_control().is_err());
}

#[tokio::test]
async fn delete_session_selected_skills_mcp_tools_and_missing_history_404() {
    let mut h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();

    let missing_history = client
        .get(format!("{}/v1/sessions/nonexistent/history", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_history.status(), StatusCode::NOT_FOUND);

    let dead_session = h._tmp.path().join("sessions/sess-old.jsonl");
    let record = serde_json::to_string(&TranscriptRecord {
        session_id: "sess-old".into(),
        sequence: 1,
        timestamp_ms: 100,
        context_branch_id: None,
        event: TranscriptEvent::UserMessage {
            content: UserMessageContent::from("old"),
        },
    })
    .unwrap();
    std::fs::write(&dead_session, format!("{record}\n")).unwrap();
    let delete_ok = client
        .delete(format!("{}/v1/sessions/sess-old", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(delete_ok.status(), StatusCode::NO_CONTENT);
    assert!(!dead_session.exists());

    let prompt_resp = client
        .post(h.instance_url("/v1/prompts"))
        .bearer_auth(&h.token)
        .json(&json!({
            "session_id": "sess-test-1",
            "submission_id": "sub-skill",
            "text": "check docs",
            "selected_skills": ["zh-tech-writing", "zh-tech-writing"],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(prompt_resp.status(), StatusCode::ACCEPTED);
    match h.engine.recv_control().await.unwrap() {
        SessionEngineControl::Command(SessionEngineCommand::Request(
            crate::session::SessionCommand::SubmitPrompt(sub),
        )) => {
            assert_eq!(sub.content.selected_skills, vec!["zh-tech-writing"]);
        }
        other => panic!("unexpected control: {other:?}"),
    }

    h.event_tx
        .send(SessionTransportEvent::McpToolsDiscovered(vec![
            crate::tool::mcp::McpServerCatalogEntry {
                name: "docs".to_string(),
                enabled: true,
                status: crate::tool::mcp::McpServerStatus::Online {
                    tools: Arc::from([crate::tool::mcp::McpToolCatalogEntry {
                        name: "search".to_string(),
                        description: "Search docs".to_string(),
                    }]),
                },
            },
        ]))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let state: Value = client
        .get(format!("{}/v1/state", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        state["settings"]["mcp_servers"][0]["tools"][0]["name"],
        "search"
    );
}

#[tokio::test]
async fn redacted_transcript_and_session_title_are_restored_in_web_api() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let sessions_dir = h._tmp.path().join("sessions");
    let maps_dir = sessions_dir.join("maps");
    std::fs::create_dir_all(&maps_dir).unwrap();

    let map_key = "EMAIL:abcdefgh";
    let placeholder = "{|>EMAIL:abcdefgh<|}";
    std::fs::write(
        maps_dir.join("sess-redacted.json"),
        serde_json::to_vec(&json!({ map_key: "alice@example.com" })).unwrap(),
    )
    .unwrap();

    let records = [
        workspace_record("sess-redacted", &h._tmp.path().join("workspace")),
        TranscriptRecord {
            session_id: "sess-redacted".into(),
            sequence: 2,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::SessionTitle {
                title: format!("Email {placeholder}"),
            },
        },
        TranscriptRecord {
            session_id: "sess-redacted".into(),
            sequence: 3,
            timestamp_ms: 101,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: UserMessageContent::from(format!("contact {placeholder}")),
            },
        },
        TranscriptRecord {
            session_id: "sess-redacted".into(),
            sequence: 4,
            timestamp_ms: 102,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: format!("sent to {placeholder}"),
            },
        },
    ];
    let body = records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        sessions_dir.join("sess-redacted.jsonl"),
        format!("{body}\n"),
    )
    .unwrap();

    let previous = crate::session::redact::active_snapshot();
    crate::session::redact::install(h._tmp.path(), &sessions_dir);

    let list_res: Value = client
        .get(format!("{}/v1/sessions", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msgs_res: Value = client
        .get(format!("{}/v1/sessions/sess-redacted/messages", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let hist_res: Value = client
        .get(format!("{}/v1/sessions/sess-redacted/history", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    crate::session::redact::restore_active(previous);

    let session_title = list_res["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "sess-redacted")
        .and_then(|s| s["title"].as_str())
        .unwrap();
    assert_eq!(session_title, "Email alice@example.com");
    assert_eq!(msgs_res["messages"][0]["text"], "contact alice@example.com");
    assert_eq!(msgs_res["messages"][1]["text"], "sent to alice@example.com");
    assert!(hist_res["entries"].as_array().unwrap().iter().any(|entry| {
        entry["label"]
            .as_str()
            .is_some_and(|label| label.contains("alice@example.com"))
    }));
}

#[tokio::test]
async fn multimedia_attachment_upload_accepts_pdf_audio_video_and_rejects_unknown() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let boundary = "----letcodeMediaBoundary";

    let build_body = |name: &str, mime: &str, bytes: &[u8]| {
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        body
    };

    for (name, mime, bytes, expected_mime) in [
        (
            "spec.pdf",
            "application/pdf",
            b"%PDF-1.4\nsample".as_slice(),
            "application/pdf",
        ),
        (
            "notes.md",
            "text/markdown",
            b"# hello\nworld".as_slice(),
            "text/markdown",
        ),
        (
            "data.json",
            "application/json",
            b"{\"ok\":true}".as_slice(),
            "application/json",
        ),
        (
            "LICENSE",
            "application/octet-stream",
            b"MIT License\n".as_slice(),
            "text/plain",
        ),
        (
            "Makefile",
            "application/octet-stream",
            b"all:\n\techo ok\n".as_slice(),
            "text/plain",
        ),
        (
            "Dockerfile",
            "application/octet-stream",
            b"FROM alpine:3.20\n".as_slice(),
            "text/plain",
        ),
    ] {
        let resp = client
            .post(format!("{}/v1/attachments", h.base_url))
            .bearer_auth(&h.token)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(build_body(name, mime, bytes))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED, "failed for {name}");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["mime"], expected_mime);
        assert_eq!(body["label"], name);
    }

    for (name, mime, bytes) in [
        ("voice.mp3", "audio/mpeg", b"binarydata".as_slice()),
        ("clip.mp4", "video/mp4", b"binarydata".as_slice()),
        (
            "report.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            b"binarydata".as_slice(),
        ),
        ("archive.zip", "application/zip", b"binarydata".as_slice()),
        (
            "a.out",
            "application/octet-stream",
            b"\x7fELF\x02\x01\x01\x00".as_slice(),
        ),
    ] {
        let bad_resp = client
            .post(format!("{}/v1/attachments", h.base_url))
            .bearer_auth(&h.token)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(build_body(name, mime, bytes))
            .send()
            .await
            .unwrap();
        assert_eq!(
            bad_resp.status(),
            StatusCode::BAD_REQUEST,
            "expected reject for {name}"
        );
    }
}

#[tokio::test]
async fn child_sessions_and_child_messages_endpoints_project_and_restore() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let sessions_dir = h._tmp.path().join("sessions");
    let children_dir = sessions_dir.join("children");
    std::fs::create_dir_all(&children_dir).unwrap();

    let parent_records = [
        TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: 1,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::SubagentStarted {
                run_id: "run-1".into(),
                parent_session_id: "sess-test-1".into(),
                parent_run_id: "root".into(),
                child_session_id: "child-1".into(),
                agent_name: "explorer".into(),
                summary: "inspect server routes".into(),
                pool_ordinal: 1,
            },
        },
        TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: 2,
            timestamp_ms: 200,
            context_branch_id: None,
            event: TranscriptEvent::SubagentResult {
                run_id: "run-1".into(),
                parent_session_id: "sess-test-1".into(),
                parent_run_id: "root".into(),
                child_session_id: "child-1".into(),
                agent_name: "explorer".into(),
                status: "completed".into(),
                summary: "found 3 routes".into(),
                background: false,
                structured_result: None,
            },
        },
    ];
    let parent_body = parent_records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        sessions_dir.join("sess-test-1.jsonl"),
        format!("{parent_body}\n"),
    )
    .unwrap();

    let child_records = [
        TranscriptRecord {
            session_id: "child-1".into(),
            sequence: 1,
            timestamp_ms: 110,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: UserMessageContent::from("list routes in src/server/routes.rs"),
            },
        },
        TranscriptRecord {
            session_id: "child-1".into(),
            sequence: 2,
            timestamp_ms: 150,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "Found /v1/state, /v1/events, and /v1/prompts.".into(),
            },
        },
    ];
    let child_body = child_records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        children_dir.join("child-1.jsonl"),
        format!("{child_body}\n"),
    )
    .unwrap();

    use crate::event_store::archive_index;
    let root = sessions_dir.join("sess-test-1.jsonl");
    let child = children_dir.join("child-1.jsonl");
    let root_archive = archive_index::transcript_path(&sessions_dir, "sess-test-1");
    let child_archive = archive_index::child_transcript_path(&sessions_dir, "child-1");
    for archived in [false, true] {
        if archived {
            archive_index::ensure_archive_subdirs(&sessions_dir).unwrap();
            for (path, target) in [(&root, &root_archive), (&child, &child_archive)] {
                let data = std::fs::read(path).unwrap();
                std::fs::write(target, zstd::stream::encode_all(&data[..], 1).unwrap()).unwrap();
                std::fs::remove_file(path).unwrap();
            }
        }
        let list_res: Value = client
            .get(format!("{}/v1/sessions/current/children", h.base_url))
            .bearer_auth(&h.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let children = list_res["children"].as_array().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0]["child_session_id"], "child-1");
        assert_eq!(children[0]["agent_name"], "explorer");
        assert_eq!(children[0]["status"], "completed");

        let msgs_res: Value = client
            .get(format!(
                "{}/v1/sessions/current/children/child-1/messages",
                h.base_url
            ))
            .bearer_auth(&h.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let messages = msgs_res["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(
            messages[1]["text"],
            "Found /v1/state, /v1/events, and /v1/prompts."
        );
    }
    assert!(root_archive.is_file() && child_archive.is_file());
    assert!(!root.exists() && !child.exists());
}

#[tokio::test]
async fn child_session_done_and_error_transition_live_status_out_of_running() {
    use crate::session::{AssistantDeltaEvent, ErrorEvent, SessionEvent};

    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();

    for (child_id, terminal) in [
        ("child-hist-ok", None),
        (
            "child-hist-err",
            Some(SessionEvent::Error(ErrorEvent::new("failed"))),
        ),
    ] {
        h.event_tx
            .send(SessionTransportEvent::ChildSessionEvent {
                child_session_id: child_id.into(),
                agent_name: Some("historian".into()),
                parent_tool_call_id: None,
                event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("working")),
            })
            .unwrap();
        if let Some(err_event) = terminal {
            h.event_tx
                .send(SessionTransportEvent::ChildSessionEvent {
                    child_session_id: child_id.into(),
                    agent_name: Some("historian".into()),
                    parent_tool_call_id: None,
                    event: err_event,
                })
                .unwrap();
        }
        h.event_tx
            .send(SessionTransportEvent::ChildSessionEvent {
                child_session_id: child_id.into(),
                agent_name: Some("historian".into()),
                parent_tool_call_id: None,
                event: SessionEvent::Done,
            })
            .unwrap();
    }

    tokio::time::sleep(Duration::from_millis(50)).await;

    let list_res: Value = client
        .get(format!("{}/v1/sessions/current/children", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let children = list_res["children"].as_array().unwrap();
    let status_for = |id: &str| {
        children
            .iter()
            .find(|c| c["child_session_id"] == id)
            .and_then(|c| c["status"].as_str())
    };
    assert_eq!(status_for("child-hist-ok"), Some("completed"));
    assert_eq!(status_for("child-hist-err"), Some("failed"));
}

#[tokio::test]
async fn background_results_match_live_events_and_persist_without_duplicates() {
    use crate::session::subagent::{StructuredSubagentResult, SubagentRunSummary, SubagentStatus};

    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let mut stream = client
        .get(h.instance_url("/v1/events?session_id=sess-test-1"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .bytes_stream();
    let mut records = Vec::new();
    let mut payloads = Vec::new();
    for (index, status) in [
        SubagentStatus::Completed,
        SubagentStatus::Failed,
        SubagentStatus::TimedOut,
        SubagentStatus::Cancelled,
    ]
    .into_iter()
    .enumerate()
    {
        let run_id = format!("run-{index}");
        let structured = StructuredSubagentResult::from_model_output(
            r#"{"status":"done","summary":"finished","findings":["finding"],"validation":["checked"]}"#,
            &run_id,
            "child-1",
        );
        let result = SubagentRunSummary {
            plain_result: false,
            run_id: run_id.clone(),
            child_session_id: "child-1".into(),
            agent_name: "explorer".into(),
            status,
            failure_kind: None,
            summary: "finished".into(),
            structured_result: structured.clone(),
        };
        records.push(TranscriptRecord {
            session_id: "sess-test-1".into(),
            sequence: index as u64 + 1,
            timestamp_ms: index as u128 + 1,
            context_branch_id: None,
            event: TranscriptEvent::SubagentResult {
                run_id,
                parent_session_id: "sess-test-1".into(),
                parent_run_id: "root".into(),
                child_session_id: "child-1".into(),
                agent_name: "explorer".into(),
                status: status.as_str().into(),
                summary: result.summary.clone(),
                background: true,
                structured_result: Some(structured),
            },
        });
        h.event_tx
            .send(SessionTransportEvent::BackgroundSubagentCompleted {
                parent_session_id: h.bridge.current_session_id(),
                parent_tool_call_id: None,
                result,
            })
            .unwrap();
        let payload = tokio::time::timeout(Duration::from_secs(2), async {
            let mut buffer = String::new();
            loop {
                let chunk = stream.next().await.unwrap().unwrap();
                buffer.push_str(std::str::from_utf8(&chunk).unwrap());
                for frame in buffer.split("\n\n") {
                    if frame.contains("event: child_session_summary")
                        && let Some(data) =
                            frame.lines().find_map(|line| line.strip_prefix("data: "))
                        && let Ok(envelope) = serde_json::from_str::<Value>(data)
                    {
                        return envelope["payload"].clone();
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(payload["status"], status.as_str());
        payloads.push(payload);
    }
    let mut historian = records[0].clone();
    if let TranscriptEvent::SubagentResult { agent_name, .. } = &mut historian.event {
        *agent_name = "historian".into();
    }
    assert!(project_history_messages(&[historian]).is_empty());
    let mut foreground = records[0].clone();
    foreground.sequence = 5;
    if let TranscriptEvent::SubagentResult {
        run_id, background, ..
    } = &mut foreground.event
    {
        *run_id = "foreground".into();
        *background = false;
    }
    let mut legacy = serde_json::to_value(&foreground).unwrap();
    legacy.as_object_mut().unwrap().remove("background");
    let legacy: TranscriptRecord = serde_json::from_value(legacy).unwrap();
    assert!(project_history_messages(&[legacy]).is_empty());
    records.push(foreground);
    let mut duplicate = records[0].clone();
    duplicate.sequence = 6;
    records.push(duplicate);
    let body = records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        h._tmp.path().join("sessions/sess-test-1.jsonl"),
        format!("{body}\n"),
    )
    .unwrap();
    let history: Value = client
        .get(format!("{}/v1/sessions/current/messages", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let messages = history["messages"].as_array().unwrap();
    assert_eq!(messages.len(), payloads.len());
    for (message, payload) in messages.iter().zip(payloads) {
        assert_eq!(
            message["id"],
            format!("subagent-result-{}", payload["run_id"].as_str().unwrap())
        );
        assert_eq!(message["role"], "activity");
        for field in [
            "run_id",
            "child_session_id",
            "agent_name",
            "status",
            "summary",
            "structured_result",
        ] {
            assert_eq!(message["subagent_result"][field], payload[field], "{field}");
        }
    }
}

async fn config_revision(client: &reqwest::Client, base: &str, token: &str) -> String {
    let snapshot: Value = client
        .get(format!("{base}/v1/config"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    snapshot["revision"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn agents_and_config_endpoints_manage_providers_and_subagents() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let config_path = h._tmp.path().join("letcode.toml");
    std::fs::write(
        &config_path,
        r#"config_version = 1
active_provider = "openai"

[subagents]
mode = "expert"

[providers.openai]
protocol = "responses"
model = "gpt-5"

[providers.openai.endpoints]
base_url = "https://api.openai.com/v1"

[providers.openai.auth]
type = "bearer"
credential = "sk-initial"

[providers.openai.models.gpt-5]
"#,
    )
    .unwrap();

    let cfg: Value = client
        .get(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg["active_provider"], "openai");
    assert_eq!(cfg["subagents_mode"], "expert");
    assert_eq!(cfg["providers"][0]["name"], "openai");
    assert_eq!(cfg["providers"][0]["has_credential"], true);

    let updated: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": cfg["revision"],
            "subagents_mode": "swarm",
            "upsert_provider": {
                "name": "anthropic",
                "protocol": "anthropic",
                "base_url": "https://api.anthropic.com",
                "default_model": "claude-sonnet-4-5",
                "api_key": "sk-ant-test"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["subagents_mode"], "swarm");
    assert_eq!(updated["providers"].as_array().unwrap().len(), 2);
    assert_ne!(updated["revision"], cfg["revision"]);
    assert_eq!(
        updated["revision"],
        config_revision(&client, &h.base_url, &h.token).await
    );

    let agents: Value = client
        .get(format!("{}/v1/agents", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        agents["experts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["agent_name"] == "explorer")
    );
}

#[tokio::test]
async fn config_model_and_credential_updates_preserve_unspecified_fields() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let config_path = h._tmp.path().join("letcode.toml");
    std::fs::write(
        &config_path,
        r#"config_version = 1
active_provider = "edgeapp"

[agents.explorer]
allowed_models = ["edgeapp/gpt-5"]

[providers.edgeapp]
protocol = "responses"
model = "gpt-5"
capabilities.parallel_tool_calls = true

[providers.edgeapp.endpoints]
base_url = "https://api.openai.com/v1"

[providers.edgeapp.auth]
type = "bearer"
credential = "sk-stored"

[providers.edgeapp.models.gpt-5]
display = "GPT-5"
generation.max_output_tokens = 4096

[providers.edgeapp.models.budget-model]
protocol = "anthropic"
capabilities.reasoning = true
generation.max_output_tokens = 4096
protocol_settings.anthropic.anthropic_thinking = { mode = "budget", budget_tokens = 1024 }
"#,
    )
    .unwrap();

    let initial_text = client
        .get(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!initial_text.contains("sk-stored"));
    let initial: Value = serde_json::from_str(&initial_text).unwrap();
    let provider = &initial["providers"][0];
    assert_eq!(provider["credential_env"], Value::Null);
    assert_eq!(provider["has_stored_credential"], true);
    assert_eq!(provider["credential_source"], "inline");
    assert_eq!(provider["default_credential_env"], "EDGEAPP_API_KEY");
    assert!(
        provider["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|model| model["id"] == "budget-model" && model["supports_reasoning"] == true)
    );

    let upserted: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": initial["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "display_name": "GPT-5 mini",
                "protocol": "completions",
                "context_window": 64000,
                "max_output_tokens": 1024,
                "reasoning_effort": "high",
                "reasoning_efforts": ["low", "high"],
                "supports_tools": false,
                "supports_reasoning": true,
                "supports_input_images": true,
                "parallel_tool_calls": true,
                "set_default": true
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let provider = &upserted["providers"][0];
    assert_eq!(provider["default_model"], "gpt-5-mini");
    assert_eq!(provider["protocol"], "responses");
    assert_eq!(provider["base_url"], "https://api.openai.com/v1");
    assert_eq!(provider["has_stored_credential"], true);
    let model = provider["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["label"], "GPT-5 mini");
    assert_eq!(model["display_name"], "GPT-5 mini");
    assert_eq!(model["protocol"], "completions");
    assert_eq!(model["context_window"], 64000);
    assert_eq!(model["max_output_tokens"], 1024);
    assert_eq!(model["reasoning_effort"], "high");
    assert_eq!(model["reasoning_efforts"], json!(["low", "high"]));
    assert_eq!(model["supports_tools"], false);
    assert_eq!(model["supports_reasoning"], true);
    assert_eq!(model["supports_input_images"], true);
    assert_eq!(model["parallel_tool_calls"], true);

    let saved = std::fs::read_to_string(&config_path).unwrap();
    assert!(saved.contains("display = \"GPT-5 mini\""));
    assert!(!saved.contains("display_name"));
    assert!(saved.contains("reasoning_effort = \"high\""));
    assert!(saved.contains("max_output_tokens = 1024"));

    let edited: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": upserted["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "context_window": 32000
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model = edited["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["context_window"], 32000);
    assert_eq!(model["display_name"], "GPT-5 mini");
    assert_eq!(model["protocol"], "completions");
    assert_eq!(model["max_output_tokens"], 1024);
    assert_eq!(model["reasoning_efforts"], json!(["low", "high"]));
    assert_eq!(model["parallel_tool_calls"], true);
    assert_eq!(edited["providers"][0]["default_model"], "gpt-5-mini");

    let cleared: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": edited["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "display_name": null,
                "protocol": null,
                "context_window": null,
                "max_output_tokens": null,
                "reasoning_efforts": [],
                "supports_tools": null,
                "parallel_tool_calls": false
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model = cleared["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["display_name"], Value::Null);
    assert_eq!(model["protocol"], Value::Null);
    assert_eq!(model["max_output_tokens"], Value::Null);
    assert_eq!(model["reasoning_efforts"], json!([]));
    assert_eq!(model["supports_tools"], Value::Null);
    assert_eq!(model["parallel_tool_calls"], false);
    assert_eq!(model["context_window"], Value::Null);
    assert_eq!(model["reasoning_effort"], "high");
    assert_eq!(model["supports_reasoning"], true);
    assert_eq!(model["supports_input_images"], true);

    let mut revision = cleared["revision"].clone();
    for display in [json!("updates"), Value::Null] {
        let updated: Value = client
            .patch(format!("{}/v1/config", h.base_url))
            .bearer_auth(&h.token)
            .json(&json!({
                "revision": revision,
                "upsert_model": {
                    "provider": "edgeapp",
                    "model_id": "budget-model",
                    "thinking_display": display
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        revision = updated["revision"].clone();
        let model = updated["providers"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|model| model["id"] == "budget-model")
            .unwrap();
        assert_eq!(model["thinking_display"], display);
        let saved: toml::Value =
            toml::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        let thinking = &saved["providers"]["edgeapp"]["models"]["budget-model"]["protocol_settings"]
            ["anthropic"]["anthropic_thinking"];
        assert_eq!(thinking["budget_tokens"].as_integer(), Some(1024));
        assert_eq!(
            thinking.get("display").and_then(toml::Value::as_str),
            display.as_str()
        );
    }

    let anthropic_switched: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": revision,
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "model_override": "openai/gpt-5-mini",
                "protocol": "anthropic"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model = anthropic_switched["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["model_override"], "openai/gpt-5-mini");
    assert_eq!(model["protocol"], "anthropic");
    let saved = std::fs::read_to_string(&config_path).unwrap();
    let parsed: toml::Value = toml::from_str(&saved).unwrap();
    let mini = &parsed["providers"]["edgeapp"]["models"]["gpt-5-mini"];
    assert_eq!(mini["model_override"].as_str(), Some("openai/gpt-5-mini"));
    assert!(mini.get("protocol_settings").is_none());

    let display_only: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": anthropic_switched["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "thinking_display": "updates"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model = display_only["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["thinking_display"], "updates");

    let invalid_display_resp = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": display_only["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "thinking_display": "invalid-mode"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_display_resp.status(), StatusCode::BAD_REQUEST);
    let invalid_body: Value = invalid_display_resp.json().await.unwrap();
    assert_eq!(invalid_body["error"]["code"], "config_invalid_binding");
    assert_eq!(
        invalid_body["error"]["details"]["failure_code"],
        "invalid_anthropic_settings"
    );
    assert_eq!(
        invalid_body["error"]["details"]["detail"],
        "anthropic_thinking.display must be summarized, omitted, or updates"
    );

    let cleared_display: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": display_only["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "thinking_display": null
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model = cleared_display["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["thinking_display"], Value::Null);

    let switched_back: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": cleared_display["revision"],
            "upsert_model": {
                "provider": "edgeapp",
                "model_id": "gpt-5-mini",
                "model_override": null,
                "protocol": "responses"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model = switched_back["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "gpt-5-mini")
        .unwrap();
    assert_eq!(model["model_override"], Value::Null);
    assert_eq!(model["protocol"], "responses");
    let saved = std::fs::read_to_string(&config_path).unwrap();
    let parsed: toml::Value = toml::from_str(&saved).unwrap();
    let mini = &parsed["providers"]["edgeapp"]["models"]["gpt-5-mini"];
    assert!(mini.get("model_override").is_none());
    assert!(mini.get("protocol_settings").is_none());

    let credential_from_env: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": switched_back["revision"],
            "upsert_provider": {
                "name": "edgeapp",
                "protocol": "responses",
                "base_url": "https://example.invalid/v1",
                "default_model": "gpt-5-mini",
                "api_key": "",
                "credential_env": "PATH"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let provider = &credential_from_env["providers"][0];
    assert_eq!(provider["credential_env"], "PATH");
    assert_eq!(provider["credential_source"], "environment");
    assert_eq!(provider["has_stored_credential"], true);
    assert_eq!(provider["has_credential"], true);
    assert!(!credential_from_env.to_string().contains("sk-stored"));

    let inline_cleared = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": credential_from_env["revision"],
            "upsert_provider": {
                "name": "edgeapp",
                "protocol": "responses",
                "base_url": "https://example.invalid/v1",
                "default_model": "gpt-5-mini",
                "api_key": null,
                "credential_env": null
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(inline_cleared.status(), StatusCode::BAD_REQUEST);
    let error: Value = inline_cleared.json().await.unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("auth.credential")
    );

    let delete_model = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": credential_from_env["revision"],
            "delete_model": { "provider": "edgeapp", "model_id": "gpt-5" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(delete_model.status(), StatusCode::BAD_REQUEST);
    let error: Value = delete_model.json().await.unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("agents.explorer.allowed_models")
    );

    let delete_provider = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": credential_from_env["revision"],
            "delete_provider": "edgeapp"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(delete_provider.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn config_advanced_fields_and_default_entries_roundtrip() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let config_path = h._tmp.path().join("letcode.toml");
    std::fs::write(
        &config_path,
        r#"config_version = 1
active_provider = "ant"

[providers.ant]
protocol = "anthropic"
model = "claude-sonnet-4-5"

[providers.ant.endpoints]
base_url = "https://api.anthropic.com"

[providers.ant.auth]
type = "bearer"
credential = "sk-ant-test"

[providers.ant.models.claude-sonnet-4-5]
"#,
    )
    .unwrap();

    let initial: Value = client
        .get(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let timeout_path = json!(["global", "retry", "max_attempts"]);
    let timeout_entry = initial["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == timeout_path)
        .expect("default global.retry.max_attempts entry");
    assert_eq!(timeout_entry["is_default"], true);
    assert_eq!(timeout_entry["display"], "50");

    let updated_model: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": initial["revision"],
            "upsert_model": {
                "provider": "ant",
                "model_id": "claude-sonnet-4-5",
                "advanced": {
                    "temperature": 0.4,
                    "cache_enabled": true,
                    "anthropic_thinking_mode": "budget",
                    "anthropic_thinking_budget": 2048,
                    "anthropic_betas": ["interleaved-thinking-2025-05-14"]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let model_adv = &updated_model["providers"][0]["models"][0]["advanced"];
    assert_eq!(model_adv["temperature"], 0.4);
    assert_eq!(model_adv["cache_enabled"], true);
    assert_eq!(model_adv["anthropic_thinking_mode"], "budget");
    assert_eq!(model_adv["anthropic_thinking_budget"], 2048);
    assert_eq!(
        model_adv["anthropic_betas"],
        json!(["interleaved-thinking-2025-05-14"])
    );

    let cleared_model: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": updated_model["revision"],
            "upsert_model": {
                "provider": "ant",
                "model_id": "claude-sonnet-4-5",
                "advanced": {
                    "temperature": null,
                    "cache_enabled": null,
                    "anthropic_thinking_mode": null,
                    "anthropic_thinking_budget": null,
                    "anthropic_betas": null
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        cleared_model["providers"][0]["models"][0]["advanced"],
        json!({})
    );
    let toml_after_clear = std::fs::read_to_string(&config_path).unwrap();
    assert!(!toml_after_clear.contains("protocol_settings"));
    assert!(!toml_after_clear.contains("generation"));
    assert!(!toml_after_clear.contains("cache"));

    let updated_provider: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": cleared_model["revision"],
            "upsert_provider": {
                "name": "ant",
                "protocol": "anthropic",
                "base_url": "https://api.anthropic.com",
                "default_model": "claude-sonnet-4-5",
                "advanced": {
                    "connect_timeout_secs": 15,
                    "headers": { "X-Custom-Header": "val" }
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let prov_adv = &updated_provider["providers"][0]["advanced"];
    assert_eq!(prov_adv["connect_timeout_secs"], 15);
    assert_eq!(prov_adv["headers"]["X-Custom-Header"], "val");

    let set_global: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": updated_provider["revision"],
            "set_entry": {
                "path": ["global", "retry", "max_attempts"],
                "kind": "integer",
                "value": "10"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let overridden = set_global["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == timeout_path)
        .unwrap();
    assert_eq!(overridden["is_default"], false);
    assert_eq!(overridden["display"], "10");

    let reset_global: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": set_global["revision"],
            "set_entry": {
                "path": ["global", "retry", "max_attempts"],
                "kind": "integer",
                "delete": true
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let restored = reset_global["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == timeout_path)
        .unwrap();
    assert_eq!(restored["is_default"], true);
    assert_eq!(restored["display"], "50");
    let toml_after_reset = std::fs::read_to_string(&config_path).unwrap();
    assert!(!toml_after_reset.contains("[global"));
}

#[tokio::test]
async fn multi_session_concurrency_and_cross_session_routing() {
    let tmp = TempDir::new().expect("temp dir");
    let sessions_dir = tmp.path().join("sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let workspace_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();

    let write_session_file = |id: &str| {
        let record = serde_json::to_string(&TranscriptRecord {
            session_id: id.into(),
            sequence: 1,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::SessionStarted {
                model: "openai/gpt-5".into(),
            },
        })
        .unwrap();
        std::fs::write(
            sessions_dir.join(format!("{id}.jsonl")),
            format!("{record}\n"),
        )
        .unwrap();
    };
    write_session_file("sess-1");

    let manager = test_manager(&workspace_dir, &sessions_dir);
    let factory_manager = manager.clone();
    let spawned_handles: Arc<
        std::sync::Mutex<
            std::collections::HashMap<
                String,
                (
                    mpsc::UnboundedReceiver<SessionEngineControl>,
                    SessionTransportEventSender,
                ),
            >,
        >,
    > = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let next_id = Arc::new(AtomicUsize::new(2));
    let handles_for_factory = spawned_handles.clone();
    let sessions_dir_for_factory = sessions_dir.clone();

    let factory: SessionFactory = Arc::new(move |launch| {
        let session_id = match launch {
            SessionLaunch::Resume(id) => id,
            SessionLaunch::Create(_) => {
                let n = next_id.fetch_add(1, Ordering::Relaxed);
                let id = format!("sess-{n}");
                let record = serde_json::to_string(&TranscriptRecord {
                    session_id: id.clone(),
                    sequence: 1,
                    timestamp_ms: 200,
                    context_branch_id: None,
                    event: TranscriptEvent::SessionStarted {
                        model: "openai/gpt-5".into(),
                    },
                })?;
                std::fs::write(
                    sessions_dir_for_factory.join(format!("{id}.jsonl")),
                    format!("{record}\n"),
                )?;
                id
            }
        };
        let projection = SessionEngineProjection {
            session_id: session_id.clone(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            permission_mode_label: "default".to_string(),
            fast_mode_tier: None,
            api_key_configured: true,
            fake_client: None,
            redact_enabled: true,
        };
        let (engine, ctrl_rx, event_tx) =
            SessionEngine::new_managed(factory_manager.clone(), projection.clone());
        handles_for_factory
            .lock()
            .unwrap()
            .insert(session_id, (ctrl_rx, event_tx));
        Ok(StartedSession {
            engine,
            projection,
            reasoning_effort: None,
            restored: None,
            models: vec![ModelCatalogEntry {
                provider: "openai".into(),
                id: "openai/gpt-5-mini".to_string(),
                label: "GPT-5 mini".to_string(),
                context_window_tokens: Some(64_000),
                supports_input_images: false,
                supports_input_pdf: false,
                reasoning: ModelCatalogReasoning {
                    effort: None,
                    efforts: Vec::new(),
                },
            }],
        })
    });

    let token = "multi-session-token".to_string();
    let auth = Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap());
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let initial = ServerInitialState {
        workspace_dir: workspace_dir.clone(),
        session_id: "sess-1".to_string(),
        session_title: Some("First".to_string()),
        model_id: "openai/gpt-5".to_string(),
        model_label: "GPT-5".to_string(),
        reasoning_effort: None,
        permission_mode: "default".to_string(),
        fast_mode_tier: None,
        fake_client: None,
        redact_enabled: false,
        skills: Vec::new(),
        models: vec![ModelOptionView {
            id: "openai/gpt-5".to_string(),
            label: "GPT-5".to_string(),
            context_window_tokens: Some(128_000),
            supports_input_images: false,
            supports_input_pdf: false,
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
        }],
    };

    let (engine1, mut ctrl1, event_tx1) =
        SessionEngine::new_managed(manager, test_projection(&initial));
    let sessions = WebSessions::new(engine1, initial, push.clone(), Some(factory));
    let router = build_router(AppState {
        auth,
        sessions: sessions.clone(),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: tmp.path().join("letcode.toml"),
        web_enabled: false,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    let base_url = format!("http://{addr}");
    let client = reqwest::Client::new();

    // Start a turn in sess-1 so it is actively running.
    event_tx1.send(SessionTransportEvent::TurnStarted).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let state1: Value = client
        .get(format!("{base_url}/v1/state?session_id=sess-1"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state1["session"]["id"], "sess-1");
    assert_eq!(state1["session"]["status"], "running");

    // Create sess-2 while sess-1 is still running.
    let create_resp = client
        .post(format!("{base_url}/v1/sessions"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: Value = create_resp.json().await.unwrap();
    assert_eq!(created["session_id"], "sess-2");
    let instance1 = state1["instance_id"].as_str().unwrap();
    let instance2 = created["instance_id"].as_str().unwrap();
    assert_ne!(instance1, instance2);
    assert_eq!(created["snapshot"]["instance_id"], instance2);
    assert_eq!(created["snapshot"]["session"]["status"], "idle");
    assert_eq!(created["snapshot"]["settings"]["redact_enabled"], true);
    assert_eq!(
        created["snapshot"]["settings"]["models"][0]["id"],
        "openai/gpt-5-mini"
    );

    let (mut ctrl2, event_tx2) = spawned_handles.lock().unwrap().remove("sess-2").unwrap();

    let config_path = tmp.path().join("letcode.toml");
    std::fs::write(
        &config_path,
        "config_version = 1\n[providers.local]\nbase_url = \"https://example.invalid/v1\"\napi_key = \"k\"\nmodel = \"m\"\n",
    )
    .unwrap();
    let saved = client
        .patch(format!("{base_url}/v1/settings?session_id=sess-2"))
        .bearer_auth(&token)
        .json(&json!({ "redact_enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), StatusCode::ACCEPTED);
    let saved_config = crate::configuration::AppConfig::load_from_path(&config_path).unwrap();
    assert!(!saved_config.global.redact);
    let first = sessions.bridge_for(Some("sess-1")).unwrap();
    let second = sessions.bridge_for(Some("sess-2")).unwrap();
    sessions.refresh_runtime_status(None);
    assert!(!first.snapshot().settings.redact_enabled);
    assert!(second.snapshot().settings.redact_enabled);

    let (_, _, _, mut changes) = second.replay_and_subscribe(None, None);
    event_tx2
        .send(SessionTransportEvent::RedactionChanged { enabled: false })
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), changes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.event_type, "settings_changed");
    assert_eq!(event.session_id, "sess-2");
    assert_eq!(event.payload["redact_enabled"], false);
    assert!(event.payload["redact_status"].is_null());
    assert!(!second.snapshot().settings.redact_enabled);

    // Subscribe to sess-2 SSE and confirm cross-session status updates arrive without advancing seq.
    let sse_resp = client
        .get(format!(
            "{base_url}/v1/events?session_id=sess-2&instance_id={instance2}"
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse = TestEventStream::new(sse_resp);
    let initial = sse.next("session_list").await;
    assert_eq!(initial["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(sse.next("connected").await["instance_id"], instance2);
    for index in 0..512 {
        event_tx1
            .send(SessionTransportEvent::SessionTitleUpdated {
                session_id: "sess-1".into(),
                title: format!("Title {index}"),
            })
            .unwrap();
    }
    let refreshed = sse.next("session_list").await;
    assert!(
        refreshed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "sess-1" && item["title"] == "Title 511")
    );
    event_tx1
        .send(SessionTransportEvent::SessionTitleUpdated {
            session_id: "sess-1".into(),
            title: "First".into(),
        })
        .unwrap();
    let change = sse.next("session_status_changed").await;
    assert_eq!(change["session_id"], "sess-1");
    assert_eq!(change["session"]["title"], "First");
    assert_eq!(change["session"]["is_empty_draft"], false);

    // Send prompts to both sessions independently.
    let p1 = client
        .post(format!("{base_url}/v1/prompts?instance_id={instance1}"))
        .bearer_auth(&token)
        .json(&json!({ "submission_id": "sub-1", "session_id": "sess-1", "text": "hello s1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(p1.status(), StatusCode::ACCEPTED);
    let p2 = client
        .post(format!("{base_url}/v1/prompts?instance_id={instance2}"))
        .bearer_auth(&token)
        .json(&json!({ "submission_id": "sub-2", "session_id": "sess-2", "text": "hello s2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(p2.status(), StatusCode::ACCEPTED);

    assert!(matches!(
        ctrl1.recv().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(sub))) if sub.content.text == "hello s1"
    ));
    assert!(matches!(
        ctrl2.recv().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(sub))) if sub.content.text == "hello s2"
    ));

    // Request permission in sess-1 while sess-2 is running and respond via global /v1/permissions/{id}.
    event_tx2.send(SessionTransportEvent::TurnStarted).unwrap();
    let (perm_tx, perm_rx) = oneshot::channel();
    event_tx1
        .send(SessionTransportEvent::PermissionRequested {
            event: PermissionRequestEvent {
                call_id: "call-s1".into(),
                tool_name: "bash".into(),
                summary: "echo hi".into(),
                arguments: None,
                rationale: None,
                origin_label: None,
                can_allow_always: false,
                grant_summary: None,
            },
            id: first.session_manager().test_permission(perm_tx, false),
        })
        .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    let list: Value = client
        .get(format!("{base_url}/v1/sessions"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = list["sessions"].as_array().unwrap();
    let s1_summary = items.iter().find(|item| item["id"] == "sess-1").unwrap();
    let s2_summary = items.iter().find(|item| item["id"] == "sess-2").unwrap();
    assert_eq!(s1_summary["status"], "running");
    assert_eq!(s1_summary["pending_permissions_count"], 1);
    assert_eq!(s2_summary["status"], "running");

    let state1_perm: Value = client
        .get(format!("{base_url}/v1/state?session_id=sess-1"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let req_id = state1_perm["pending_permissions"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let perm_resp = client
        .post(format!("{base_url}/v1/permissions/{req_id}"))
        .bearer_auth(&token)
        .json(&json!({ "decision": "allow_once" }))
        .send()
        .await
        .unwrap();
    assert_eq!(perm_resp.status(), StatusCode::OK);
    assert_eq!(perm_rx.await.unwrap(), PermissionResponse::AllowOnce);

    // Switching back to running sess-1 succeeds without interrupting it.
    let resume_resp = client
        .post(format!("{base_url}/v1/sessions/sess-1/resume"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(resume_resp.status(), StatusCode::OK);
    let resumed: Value = resume_resp.json().await.unwrap();
    assert_eq!(resumed["session_id"], "sess-1");
    assert_eq!(resumed["instance_id"], instance1);
    assert_eq!(resumed["snapshot"]["instance_id"], instance1);
    assert_eq!(resumed["snapshot"]["session"]["status"], "running");

    // Cannot delete running sess-2, can delete once idle.
    let del_running = client
        .delete(format!("{base_url}/v1/sessions/sess-2"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_running.status(), StatusCode::CONFLICT);

    event_tx2
        .send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        })
        .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    let del_idle = client
        .delete(format!("{base_url}/v1/sessions/sess-2"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_idle.status(), StatusCode::NO_CONTENT);

    sessions.shutdown();
    sessions.join().await;
    server_task.abort();
}

#[tokio::test]
async fn session_list_includes_all_active_drafts() {
    let tmp = TempDir::new().expect("temp dir");
    let sessions_dir = tmp.path().join("sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let workspace_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();

    let disk_records = [
        workspace_record("sess-disk", &workspace_dir),
        TranscriptRecord {
            session_id: "sess-disk".into(),
            sequence: 2,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::SessionStarted {
                model: "openai/gpt-5".into(),
            },
        },
        TranscriptRecord {
            session_id: "sess-disk".into(),
            sequence: 3,
            timestamp_ms: 101,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: UserMessageContent::from("hello"),
            },
        },
        TranscriptRecord {
            session_id: "sess-disk".into(),
            sequence: 4,
            timestamp_ms: 102,
            context_branch_id: None,
            event: TranscriptEvent::SessionTitle {
                title: "On Disk".into(),
            },
        },
    ];
    let body = disk_records
        .iter()
        .map(|record| serde_json::to_string(record).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(sessions_dir.join("sess-disk.jsonl"), format!("{body}\n")).unwrap();

    let manager = test_manager(&workspace_dir, &sessions_dir);
    let factory_manager = manager.clone();
    let spawned_handles: Arc<
        std::sync::Mutex<
            std::collections::HashMap<
                String,
                (
                    mpsc::UnboundedReceiver<SessionEngineControl>,
                    SessionTransportEventSender,
                ),
            >,
        >,
    > = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let next_id = Arc::new(AtomicUsize::new(2));
    let handles_for_factory = spawned_handles.clone();
    let factory: SessionFactory = Arc::new(move |launch| {
        let session_id = match launch {
            SessionLaunch::Resume(id) => id,
            SessionLaunch::Create(_) => format!("sess-{}", next_id.fetch_add(1, Ordering::Relaxed)),
        };
        let projection = SessionEngineProjection {
            session_id: session_id.clone(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            permission_mode_label: "default".to_string(),
            fast_mode_tier: None,
            api_key_configured: true,
            fake_client: None,
            redact_enabled: false,
        };
        let (engine, ctrl_rx, event_tx) =
            SessionEngine::new_managed(factory_manager.clone(), projection.clone());
        handles_for_factory
            .lock()
            .unwrap()
            .insert(session_id, (ctrl_rx, event_tx));
        Ok(StartedSession {
            engine,
            projection,
            reasoning_effort: None,
            restored: None,
            models: Vec::new(),
        })
    });

    let token = concat!("web-test", "-token").to_string();
    let auth = Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap());
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let initial = ServerInitialState {
        workspace_dir: workspace_dir.clone(),
        session_id: "viewer".to_string(),
        session_title: None,
        model_id: "openai/gpt-5".to_string(),
        model_label: "GPT-5".to_string(),
        reasoning_effort: None,
        permission_mode: "default".to_string(),
        fast_mode_tier: None,
        fake_client: None,
        redact_enabled: false,
        skills: Vec::new(),
        models: Vec::new(),
    };
    let (engine, _ctrl_rx, _event_tx) =
        SessionEngine::new_managed(manager, test_projection(&initial));
    let sessions = WebSessions::new(engine, initial, push.clone(), Some(factory));
    let router = build_router(AppState {
        auth,
        sessions: sessions.clone(),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: tmp.path().join("letcode.toml"),
        web_enabled: false,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    let base_url = format!("http://{addr}");
    let client = reqwest::Client::new();

    let create_session = |id: &'static str| {
        let client = client.clone();
        let base_url = base_url.clone();
        let token = token.clone();
        async move {
            let created: Value = client
                .post(format!("{base_url}/v1/sessions"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(created["session_id"], id);
            created["instance_id"].as_str().unwrap().to_owned()
        }
    };
    create_session("sess-2").await;
    create_session("sess-3").await;
    let instance4 = create_session("sess-4").await;

    spawned_handles
        .lock()
        .unwrap()
        .get("sess-3")
        .unwrap()
        .1
        .send(SessionTransportEvent::SessionTitleUpdated {
            session_id: "sess-3".into(),
            title: "Named".into(),
        })
        .unwrap();
    let prompt = client
        .post(format!("{base_url}/v1/prompts?instance_id={instance4}"))
        .bearer_auth(&token)
        .json(&json!({ "submission_id": "sub-4", "session_id": "sess-4", "text": "hello" }))
        .send()
        .await
        .unwrap();
    assert_eq!(prompt.status(), StatusCode::ACCEPTED);
    tokio::time::sleep(Duration::from_millis(40)).await;

    let list_for = |viewer: Option<&'static str>| {
        let client = client.clone();
        let base_url = base_url.clone();
        let token = token.clone();
        async move {
            let url = match viewer {
                Some(id) => format!("{base_url}/v1/sessions?session_id={id}"),
                None => format!("{base_url}/v1/sessions"),
            };
            let list: Value = client
                .get(url)
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            list["sessions"].as_array().unwrap().clone()
        }
    };
    let ids = |items: &[Value]| -> Vec<String> {
        items
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    };
    let find = |items: &[Value], id: &str| -> Value {
        items.iter().find(|item| item["id"] == id).unwrap().clone()
    };

    let viewer_items = list_for(Some("viewer")).await;
    let viewer_ids = ids(&viewer_items);
    assert!(viewer_ids.contains(&"sess-disk".to_string()));
    assert!(viewer_ids.contains(&"viewer".to_string()));
    assert!(viewer_ids.contains(&"sess-3".to_string()));
    assert!(viewer_ids.contains(&"sess-4".to_string()));
    assert!(viewer_ids.contains(&"sess-2".to_string()));
    assert_eq!(find(&viewer_items, "viewer")["is_empty_draft"], true);
    assert_eq!(find(&viewer_items, "sess-disk")["is_empty_draft"], false);
    assert_eq!(find(&viewer_items, "sess-3")["is_empty_draft"], false);
    assert_eq!(find(&viewer_items, "sess-4")["is_empty_draft"], false);

    let draft_items = list_for(Some("sess-2")).await;
    let draft_ids = ids(&draft_items);
    assert!(draft_ids.contains(&"sess-2".to_string()));
    assert!(draft_ids.contains(&"viewer".to_string()));
    assert_eq!(find(&draft_items, "sess-2")["is_empty_draft"], true);

    let resume = client
        .post(format!("{base_url}/v1/sessions/viewer/resume"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(resume.status(), StatusCode::OK);
    let default_ids = ids(&list_for(None).await);
    assert!(default_ids.contains(&"viewer".to_string()));
    assert!(default_ids.contains(&"sess-2".to_string()));

    sessions.shutdown();
    sessions.join().await;
    server_task.abort();
}

#[tokio::test]
async fn global_router_serves_global_api_without_session_engine() {
    let tmp = TempDir::new().expect("temp dir");
    let token = "global-token".to_string();
    let auth = Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap());
    let push = Arc::new(PushManager::load_or_create(tmp.path(), true, 5).unwrap());
    let config_path = tmp.path().join("letcode.toml");
    std::fs::write(
        &config_path,
        r#"config_version = 1
active_provider = "local"

[agents.historian]
provider = "local"
model = "expert-model"
fallback_to_main = true

[agents.reviewer]
allowed_models = ["local/expert-model"]
backend = "chat"

[providers.local.models.expert-model]

[providers.local]
protocol = "responses"
model = "fixture-model"

[providers.local.endpoints]
base_url = "http://127.0.0.1:1/v1"

[providers.local.auth]
type = "bearer"
credential = "fixture-key"

[providers.local.models.fixture-model]
"#,
    )
    .unwrap();
    let router = build_global_router(GlobalState {
        auth,
        push,
        config_path: config_path.clone(),
        web_enabled: false,
        config_write: Arc::new(tokio::sync::Mutex::new(())),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let health = client
        .get(format!("http://{addr}/v1/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);

    let unauthorized = client
        .get(format!("http://{addr}/v1/config"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let vapid = client
        .get(format!("http://{addr}/v1/push/vapid-public-key"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(vapid.status(), StatusCode::OK);
    let vapid: Value = vapid.json().await.unwrap();
    assert_eq!(vapid["enabled"], true);

    let catalog: Value = client
        .get(format!("http://{addr}/v1/agents"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        catalog["revision"],
        config_revision(&client, &format!("http://{addr}"), &token).await
    );
    let patch_models = client
        .patch(format!("http://{addr}/v1/agents/explorer/models"))
        .bearer_auth(&token)
        .json(&json!({ "revision": catalog["revision"], "model_ids": ["local/fixture-model"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch_models.status(), StatusCode::ACCEPTED);
    let updated: Value = patch_models.json().await.unwrap();
    assert_ne!(updated["revision"], catalog["revision"]);
    let explorer = updated["experts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["agent_name"] == "explorer")
        .unwrap();
    assert_eq!(explorer["allowed_models"], json!(["local/fixture-model"]));
    for expert in updated["experts"].as_array().unwrap() {
        assert_eq!(expert["follow_main"], false, "{expert}");
    }
    for (agent, ids, reason) in [
        ("missing", json!([]), "unknown expert agent"),
        ("explorer", json!(["invalid"]), "provider/model"),
        ("explorer", json!(["local/missing"]), "not defined"),
        (
            "explorer",
            json!(["local/fixture-model", "local/fixture-model"]),
            "duplicate",
        ),
    ] {
        let response = client
            .patch(format!("http://{addr}/v1/agents/{agent}/models"))
            .bearer_auth(&token)
            .json(&json!({ "revision": updated["revision"], "model_ids": ids }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let error: Value = response.json().await.unwrap();
        assert!(
            error["error"]["message"].as_str().unwrap().contains(reason),
            "{error}"
        );
    }
    let stale = client
        .patch(format!("http://{addr}/v1/agents/explorer/models"))
        .bearer_auth(&token)
        .json(&json!({ "revision": catalog["revision"], "model_ids": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let config: toml::Value = std::fs::read_to_string(&config_path)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        config["agents"]["explorer"]["allowed_models"],
        toml::Value::Array(vec![toml::Value::String("local/fixture-model".into())])
    );

    let mut agents = updated;
    for agent_name in ["explorer", "historian", "reviewer"] {
        for enabled in [true, false] {
            let patch = client
                .patch(format!("http://{addr}/v1/config"))
                .bearer_auth(&token)
                .json(&json!({
                    "revision": agents["revision"],
                    "set_entry": {
                        "path": ["agents", agent_name, "follow_main"],
                        "kind": "bool",
                        "value": enabled.to_string(),
                    },
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                patch.status(),
                StatusCode::OK,
                "{}",
                patch.text().await.unwrap()
            );
            let patched: Value = patch.json().await.unwrap();
            let next: Value = client
                .get(format!("http://{addr}/v1/agents"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_ne!(next["revision"], agents["revision"]);
            agents["revision"] = patched["revision"].clone();
            let expert = agents["experts"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|expert| expert["agent_name"] == agent_name)
                .unwrap();
            expert["follow_main"] = json!(enabled);
            assert_eq!(next, agents);
        }
    }
    let mut saved: toml::Value = std::fs::read_to_string(&config_path)
        .unwrap()
        .parse()
        .unwrap();
    for agent_name in ["explorer", "historian", "reviewer"] {
        let settings = saved["agents"][agent_name].as_table_mut().unwrap();
        assert_eq!(
            settings.remove("follow_main"),
            Some(toml::Value::Boolean(false))
        );
    }
    assert_eq!(saved, config);

    task.abort();
}

#[tokio::test]
async fn worker_router_is_workspace_scoped_and_rejects_global_redact() {
    let tmp = TempDir::new().expect("temp dir");
    let sessions_dir = tmp.path().join("sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let workspace_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();

    let token = "worker-token".to_string();
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let (_engine, bridge, _events) = test_bridge(
        &sessions_dir,
        ServerInitialState {
            workspace_dir: workspace_dir.clone(),
            session_id: "sess-worker".to_string(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            reasoning_effort: None,
            permission_mode: "default".to_string(),
            fast_mode_tier: None,
            fake_client: None,
            redact_enabled: false,
            skills: Vec::new(),
            models: Vec::new(),
        },
        push.clone(),
    );
    let router = build_worker_router(AppState {
        auth: Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap()),
        sessions: WebSessions::from_single(bridge),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: tmp.path().join("letcode.toml"),
        web_enabled: false,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let state = client
        .get(format!("http://{addr}/v1/state"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(state.status(), StatusCode::OK);

    let redact = client
        .patch(format!("http://{addr}/v1/settings"))
        .bearer_auth(&token)
        .json(&json!({ "redact_enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(redact.status(), StatusCode::BAD_REQUEST);

    let config = client
        .get(format!("http://{addr}/v1/config"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(config.status(), StatusCode::NOT_FOUND);

    let foreign = workspace_record("foreign", &tmp.path().join("other"));
    let message = TranscriptRecord {
        sequence: 2,
        event: TranscriptEvent::UserMessage {
            content: UserMessageContent::from("other workspace"),
        },
        ..foreign.clone()
    };
    let foreign_lines = [foreign, message]
        .iter()
        .map(|record| serde_json::to_string(record).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        sessions_dir.join("foreign.jsonl"),
        format!("{foreign_lines}\n"),
    )
    .unwrap();

    for id in ["foreign", "fore%69gn", "%20foreign%20", "%20fore%20"] {
        let messages = client
            .get(format!("http://{addr}/v1/sessions/{id}/messages"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(messages.status(), StatusCode::NOT_FOUND, "{id}");
    }

    task.abort();
}

async fn relay_capture(
    axum::extract::State(tx): axum::extract::State<mpsc::UnboundedSender<(Option<String>, String)>>,
    headers: axum::http::HeaderMap,
    body: String,
) -> StatusCode {
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let _ = tx.send((authorization, body));
    StatusCode::NO_CONTENT
}

#[tokio::test]
async fn push_relay_posts_bearer_payload_with_workspace_query() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let app = Router::new()
        .route("/relay", post(relay_capture))
        .with_state(tx);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let push = PushManager::relay(
        format!("http://{addr}/relay"),
        "relay-secret".to_string(),
        "workspace 42".to_string(),
        0,
    )
    .unwrap();
    push.send_notification(PushNotificationPayload {
        kind: "turn_finished".to_string(),
        title: "letcode".to_string(),
        body: "done".to_string(),
        session_id: "s1".to_string(),
        request_id: None,
        url: "/?view=1".to_string(),
    })
    .await;

    let (authorization, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authorization.as_deref(), Some("Bearer relay-secret"));
    let payload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        payload["url"],
        "/?view=1&workspace_id=workspace%2042&session_id=s1"
    );

    task.abort();
}

#[tokio::test]
async fn concurrent_shell_retries_share_the_start_result_after_disconnect() {
    let mut harness = TestHarness::start(Vec::new(), false, 5).await;
    let bridge = &harness.bridge;
    let submit = || bridge.submit_shell("shell-1".into(), "echo hi".into());
    let mut first = Box::pin(submit());
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    let SessionEngineControl::Command(SessionEngineCommand::RunShell {
        reply: Some(reply), ..
    }) = harness.engine.recv_control().await.unwrap()
    else {
        panic!("expected shell start");
    };
    let duplicate = submit();
    tokio::pin!(duplicate);
    assert!(futures_util::poll!(duplicate.as_mut()).is_pending());
    let conflict = bridge
        .submit_shell("shell-1".into(), "echo other".into())
        .await
        .unwrap_err();
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    reply.send(Err(anyhow::anyhow!("write failed"))).unwrap();
    for error in [first.await.unwrap_err(), duplicate.await.unwrap_err()] {
        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(error.message, "write failed");
    }

    let mut retry = Box::pin(submit());
    assert!(futures_util::poll!(retry.as_mut()).is_pending());
    let SessionEngineControl::Command(SessionEngineCommand::RunShell {
        reply: Some(reply), ..
    }) = harness.engine.recv_control().await.unwrap()
    else {
        panic!("expected retry after rejection");
    };
    drop(retry);
    let reconnected = submit();
    tokio::pin!(reconnected);
    assert!(futures_util::poll!(reconnected.as_mut()).is_pending());
    let started = TranscriptRecord {
        session_id: "sess-test-1".into(),
        sequence: 1,
        timestamp_ms: 100,
        context_branch_id: None,
        event: TranscriptEvent::UserShellStarted {
            id: "shell-1".into(),
            command: "echo hi".into(),
        },
    };
    std::fs::write(
        harness._tmp.path().join("sessions/sess-test-1.jsonl"),
        serde_json::to_string(&started).unwrap() + "\n",
    )
    .unwrap();
    harness
        .event_tx
        .send(SessionTransportEvent::UserShellStarted {
            sequence: started.sequence,
            id: "shell-1".into(),
            session_id: "sess-test-1".into(),
            command: "echo hi".into(),
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), reconnected)
        .await
        .unwrap()
        .unwrap();
    for (stream, chunk) in [
        (
            crate::tool::ToolOutputStream::Stdout,
            "界".repeat(24 * 1024),
        ),
        (crate::tool::ToolOutputStream::Stderr, "end".into()),
    ] {
        harness
            .event_tx
            .send(SessionTransportEvent::UserShellOutput {
                session_id: "sess-test-1".into(),
                id: "shell-1".into(),
                stream,
                chunk,
            })
            .unwrap();
    }
    let listed: Value = harness
        .client()
        .get(format!("{}/v1/shells", harness.base_url))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let shells = listed["shells"].as_array().unwrap();
    assert_eq!(shells.len(), 1);
    let shell = &shells[0];
    assert_eq!(shell["status"], "running");
    assert_eq!(shell["sequence"], started.sequence);
    assert_eq!(
        shell["event_seq"].as_u64(),
        bridge.snapshot().shells[0].event_seq
    );
    assert!(shell["event_seq"].is_u64());
    assert_eq!(shell["stdout"], "界".repeat((64 * 1024 - 3) / 3));
    assert_eq!(shell["stderr"], "end");
    reply.send(Ok(())).unwrap();
    submit().await.unwrap();
    assert!(harness.engine.try_recv_control().is_err());
}

#[tokio::test]
async fn shell_api_runs_cancels_and_rejects_duplicate_ids() {
    let mut harness = TestHarness::start(Vec::new(), false, 5).await;
    let client = harness.client();
    let shell_url = harness.instance_url("/v1/shells");

    let unauthorized = client
        .post(&shell_url)
        .json(&json!({ "session_id": "sess-test-1", "id": "shell-1", "command": "echo hi" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let empty_id = client
        .post(&shell_url)
        .bearer_auth(&harness.token)
        .json(&json!({ "session_id": "sess-test-1", "id": "  ", "command": "echo hi" }))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_id.status(), StatusCode::BAD_REQUEST);

    let empty_command = client
        .post(&shell_url)
        .bearer_auth(&harness.token)
        .json(&json!({ "session_id": "sess-test-1", "id": "shell-1", "command": "  " }))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_command.status(), StatusCode::BAD_REQUEST);

    let run = client
        .post(&shell_url)
        .bearer_auth(&harness.token)
        .json(&json!({ "session_id": "sess-test-1", "id": "shell-1", "command": "echo hi" }))
        .send();
    let run = tokio::spawn(run);
    let SessionEngineControl::Command(SessionEngineCommand::RunShell {
        id,
        command,
        reply: Some(reply),
    }) = harness.engine.recv_control().await.unwrap()
    else {
        panic!("expected shell start");
    };
    assert_eq!(id, "shell-1");
    assert_eq!(command, "echo hi");
    reply.send(Ok(())).unwrap();
    assert_eq!(run.await.unwrap().unwrap().status(), StatusCode::ACCEPTED);

    let duplicate = client
        .post(&shell_url)
        .bearer_auth(&harness.token)
        .json(&json!({ "session_id": "sess-test-1", "id": "shell-1", "command": "echo hi" }))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::ACCEPTED);
    assert!(harness.engine.try_recv_control().is_err());

    let conflict = client
        .post(&shell_url)
        .bearer_auth(&harness.token)
        .json(&json!({ "session_id": "sess-test-1", "id": "shell-1", "command": "rm -rf tmp" }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert!(harness.engine.try_recv_control().is_err());

    let _ = harness
        .event_tx
        .send(SessionTransportEvent::UserShellStarted {
            sequence: 42,
            id: "shell-1".to_string(),
            session_id: "sess-test-1".to_string(),
            command: "echo hi".to_string(),
        });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let state: Value = client
        .get(format!("{}/v1/state", harness.base_url))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["shells"][0]["id"], "shell-1");
    assert_eq!(state["shells"][0]["status"], "running");
    assert_eq!(state["session"]["status"], "idle");
    let cancel = client
        .delete(harness.instance_url("/v1/shells/shell-1?session_id=sess-test-1"))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), StatusCode::ACCEPTED);
    assert!(matches!(
        harness.engine.recv_control().await.unwrap(),
        SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::CancelShell { id })) if id == "shell-1"
    ));

    let _ = harness
        .event_tx
        .send(SessionTransportEvent::UserShellFinished {
            id: "shell-1".to_string(),
            session_id: "sess-test-1".to_string(),
            result: Ok(crate::tool::command::ShellResult {
                shell: "/bin/sh".to_string(),
                exit_code: Some(0),
                cancelled: true,
                stdout: crate::tool::command::ShellOutput {
                    text: "hi\n".to_string(),
                    truncated: false,
                    local_path: None,
                },
                stderr: crate::tool::command::ShellOutput {
                    text: String::new(),
                    truncated: false,
                    local_path: None,
                },
            }),
        });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let state: Value = client
        .get(format!("{}/v1/state", harness.base_url))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["shells"][0]["status"], "cancelled");
    assert_eq!(state["shells"][0]["stdout"], "hi\n");
    assert_eq!(state["shells"][0]["exit_code"], 0);
    assert_eq!(state["session"]["status"], "idle");
    assert!(state["active_turn"].is_null());

    let cancel_again = client
        .delete(harness.instance_url("/v1/shells/shell-1?session_id=sess-test-1"))
        .bearer_auth(&harness.token)
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_again.status(), StatusCode::NOT_FOUND);
    assert!(harness.engine.try_recv_control().is_err());
}

#[test]
fn shell_history_projection_marks_unfinished_commands_as_interrupted() {
    let mut records = vec![
        TranscriptRecord {
            session_id: "s1".to_string(),
            sequence: 1,
            timestamp_ms: 100,
            context_branch_id: None,
            event: TranscriptEvent::UserShellStarted {
                id: "shell-1".to_string(),
                command: "sleep 10".to_string(),
            },
        },
        TranscriptRecord {
            session_id: "s1".to_string(),
            sequence: 2,
            timestamp_ms: 200,
            context_branch_id: None,
            event: TranscriptEvent::UserShellStarted {
                id: "shell-2".to_string(),
                command: "echo ok".to_string(),
            },
        },
        TranscriptRecord {
            session_id: "s1".to_string(),
            sequence: 3,
            timestamp_ms: 300,
            context_branch_id: None,
            event: TranscriptEvent::UserShellFinished {
                id: "shell-2".to_string(),
                command: "echo ok".to_string(),
                result: Ok(crate::tool::command::ShellResult {
                    shell: "/bin/sh".to_string(),
                    exit_code: Some(0),
                    cancelled: false,
                    stdout: crate::tool::command::ShellOutput {
                        text: "ok\n".to_string(),
                        truncated: false,
                        local_path: None,
                    },
                    stderr: crate::tool::command::ShellOutput {
                        text: String::new(),
                        truncated: false,
                        local_path: None,
                    },
                }),
            },
        },
    ];

    let shells = project_shell_views(&records);
    assert_eq!(shells.len(), 2);
    assert_eq!(shells[0].sequence, Some(1));
    assert_eq!(shells[1].sequence, Some(2));
    assert_eq!(shells[0].id, "shell-1");
    assert_eq!(shells[0].status, super::protocol::ShellStatus::Error);
    assert!(
        shells[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("interrupted"))
    );
    assert_eq!(shells[1].id, "shell-2");
    assert_eq!(shells[1].status, super::protocol::ShellStatus::Finished);
    assert_eq!(shells[1].stdout, "ok\n");

    records.push(TranscriptRecord {
        session_id: "s1".into(),
        sequence: 4,
        timestamp_ms: 400,
        context_branch_id: None,
        event: TranscriptEvent::UserShellStarted {
            id: "shell-2".into(),
            command: "sleep 20".into(),
        },
    });
    let shells = project_shell_views(&records);
    assert_eq!(shells.len(), 2);
    assert_eq!(shells[1].command, "sleep 20");
    assert_eq!(shells[1].sequence, Some(4));
    assert_eq!(shells[1].status, super::protocol::ShellStatus::Error);
    assert!(shells[1].stdout.is_empty());
    assert_eq!(shells[1].exit_code, None);
}

#[tokio::test]
async fn config_updates_round_trip_shorthand_and_protocol_overrides() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let path = h._tmp.path().join("letcode.toml");
    std::fs::write(
        &path,
        r#"config_version = 1
[providers.edge]
base_url = "https://example.test/v1"
api_key = "test-key"
endpoints.responses.path = "responses"
[providers.edge.models.known]
protocol_settings.anthropic.anthropic_version = "2023-06-01"
"#,
    )
    .unwrap();
    let client = h.client();
    for mut patch in [
        json!({"upsert_provider":{"name":"edge","base_url":"https://example.test/v2","default_model":"known"}}),
        json!({"upsert_model":{"provider":"edge","model_id":"known","display_name":"Label"}}),
    ] {
        patch["revision"] = json!(config_revision(&client, &h.base_url, &h.token).await);
        client
            .patch(format!("{}/v1/config", h.base_url))
            .bearer_auth(&h.token)
            .json(&patch)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let provider = &saved["providers"]["edge"];
    assert!(provider.get("model").is_none() && provider.get("auth").is_none());
    assert!(provider["endpoints"].get("base_url").is_none());
    assert_eq!(
        provider["base_url"].as_str(),
        Some("https://example.test/v2")
    );
    let model = &provider["models"]["known"];
    assert!(model.get("generation").is_none());
    assert_eq!(
        model["protocol_settings"]["anthropic"]["anthropic_version"].as_str(),
        Some("2023-06-01")
    );
    std::fs::write(&path, "config_version = 1\n[providers.edge]\nbase_url = \"https://example.test\"\nauth.type = \"none\"\nmodel = \"one\"\n").unwrap();
    let snapshot: Value = client
        .patch(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .json(&json!({
            "revision": config_revision(&client, &h.base_url, &h.token).await,
            "upsert_model": {"provider":"edge","model_id":"two","set_default":true}
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let p = &snapshot["providers"][0];
    assert_eq!(p["default_model"], "two");
    let models = p["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert!(models.iter().any(|m| m["id"] == "one"));
}

#[tokio::test]
async fn disabling_reasoning_explicitly_suppresses_inherited_provider_efforts() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let path = h._tmp.path().join("letcode.toml");
    std::fs::write(
        &path,
        r#"config_version = 1
active_provider = "gateway"

[providers.gateway]
base_url = "https://example.test/v1"
api_key = "test-key"
model = "reasoner"
generation.reasoning_efforts = ["low", "medium", "high"]

[providers.gateway.models.reasoner]
capabilities.reasoning = true
"#,
    )
    .unwrap();
    let update = async |mut fields: serde_json::Value| {
        fields["provider"] = json!("gateway");
        fields["model_id"] = json!("reasoner");
        client
            .patch(format!("{}/v1/config", h.base_url))
            .bearer_auth(&h.token)
            .json(&json!({
                "revision": config_revision(&client, &h.base_url, &h.token).await,
                "upsert_model": fields
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    };
    update(
        json!({"supports_reasoning": false, "reasoning_effort": "omit", "reasoning_efforts": []}),
    )
    .await;
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let generation = &saved["providers"]["gateway"]["models"]["reasoner"]["generation"];
    assert_eq!(generation["reasoning_effort"].as_str(), Some("omit"));
    assert!(
        generation["reasoning_efforts"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    update(
        json!({"supports_reasoning": true, "reasoning_effort": null, "reasoning_efforts": null}),
    )
    .await;

    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let model = &saved["providers"]["gateway"]["models"]["reasoner"];
    assert!(model["generation"].get("reasoning_effort").is_none());
    assert!(model["generation"].get("reasoning_efforts").is_none());
    let config = crate::configuration::AppConfig::load_from_path(&path).unwrap();
    let route = config.runtime_catalog.route("gateway", "reasoner").unwrap();
    assert_eq!(
        route.generation_defaults.reasoning_efforts,
        ["low", "medium", "high"]
    );
}

#[tokio::test]
async fn provider_credentials_and_generation_choices_round_trip_independently() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let path = h._tmp.path().join("letcode.toml");
    let base = "https://example.invalid/v1";
    let client = h.client();
    let url = format!("{}/v1/config", h.base_url);
    let patch = async |mut payload: Value| {
        payload["revision"] = json!(config_revision(&client, &h.base_url, &h.token).await);
        client
            .patch(&url)
            .bearer_auth(&h.token)
            .json(&payload)
            .send()
            .await
    };
    let original = format!(
        "config_version = 1\n[providers.local]\nbase_url = \"{base}\"\napi_key = \"test-key\"\nmodel = \"m\"\ncapabilities.parallel_tool_calls = true\n"
    );
    std::fs::write(&path, &original).unwrap();
    let snapshot: Value = patch(json!({"upsert_provider":{"name":"local","default_model":"m","base_url":base,"credential_env":"PATH"}})).await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let p = &snapshot["providers"][0];
    assert_eq!(p["credential_source"], "environment");
    assert_eq!(p["has_stored_credential"], true);
    assert!(!snapshot.to_string().contains("test-key"));
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["providers"]["local"]["auth"]["credential"].as_str(),
        Some("test-key")
    );
    std::fs::write(&path, format!("{original}auth.type = \"bearer\"\n")).unwrap();
    patch(json!({"upsert_provider":{"name":"local","default_model":"m","base_url":base,"api_key":""}})).await.unwrap().error_for_status().unwrap();
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["providers"]["local"]["api_key"].as_str(),
        Some("test-key")
    );
    patch(json!({"upsert_model":{"provider":"local","model_id":"m","parallel_tool_calls":false}}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let config = crate::configuration::AppConfig::load_from_path(&path).unwrap();
    let route = config.runtime_catalog.route("local", "m").unwrap();
    assert!(route.capabilities.parallel_tool_calls);
    let metadata = crate::agent::request_builder::ModelRequestMetadata::from(
        &config.providers["local"].models["m"],
    );
    let build = crate::agent::request_builder::build_test_request(
        crate::agent::request_builder::TestRequestBuilderInput {
            model_id: "m",
            model: metadata.clone(),
            prelude: &[],
            history: &[crate::agent::request_builder::HistoryItem::user("Hello")],
            tools: &[],
            protected_start_index: 0,
        },
    )
    .unwrap();
    let request = crate::agent::model_request::model_request_from_prompt_plan(
        route,
        &metadata,
        &build.prompt_plan,
        &[],
    )
    .unwrap();
    let body: Value =
        serde_json::from_slice(&route.binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["parallel_tool_calls"], false);
    patch(json!({"upsert_model":{"provider":"local","model_id":"m","parallel_tool_calls":null}}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(
        saved["providers"]["local"]["models"]["m"]
            .get("capabilities")
            .is_none()
    );
}

#[tokio::test]
async fn server_hardens_svg_isolates_shells_and_exposes_array_edit_value() {
    let h = TestHarness::start(Vec::new(), false, 5).await;
    let client = h.client();
    let sessions_dir = h._tmp.path().join("sessions");
    let children_dir = sessions_dir.join("children");
    std::fs::create_dir_all(&children_dir).unwrap();

    let svg_att = crate::projection::user_content::UserAttachment::from_bytes(
        "evil.svg",
        "image/svg+xml",
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>",
    );
    let svg_id = svg_att.id.clone();
    let sess_rec = serde_json::to_string(&TranscriptRecord {
        session_id: "sess-test-1".into(),
        sequence: 1,
        timestamp_ms: 100,
        context_branch_id: None,
        event: TranscriptEvent::UserMessage {
            content: UserMessageContent::new("hi", vec![svg_att]),
        },
    })
    .unwrap();
    std::fs::write(
        sessions_dir.join("sess-test-1.jsonl"),
        format!("{sess_rec}\n"),
    )
    .unwrap();

    let svg_resp = client
        .get(format!(
            "{}/v1/sessions/sess-test-1/attachments/{svg_id}",
            h.base_url
        ))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(svg_resp.status(), StatusCode::OK);
    assert_eq!(
        svg_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        svg_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(
        svg_resp
            .headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok()),
        Some("attachment")
    );

    let other_ws = serde_json::to_string(&TranscriptRecord {
        session_id: "other-ws-sess".into(),
        sequence: 1,
        timestamp_ms: 100,
        context_branch_id: None,
        event: TranscriptEvent::SessionWorkspace {
            root: "/other/workspace".into(),
        },
    })
    .unwrap();
    std::fs::write(
        sessions_dir.join("other-ws-sess.jsonl"),
        format!("{other_ws}\n"),
    )
    .unwrap();

    let other_shells = client
        .get(format!("{}/v1/shells?session_id=other-ws-sess", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(other_shells.status(), StatusCode::NOT_FOUND);

    let other_child_rec = serde_json::to_string(&TranscriptRecord {
        session_id: "other-child".into(),
        sequence: 1,
        timestamp_ms: 100,
        context_branch_id: None,
        event: TranscriptEvent::UserMessage {
            content: UserMessageContent::new("secret child", Vec::new()),
        },
    })
    .unwrap();
    std::fs::write(
        children_dir.join("other-child.jsonl"),
        format!("{other_child_rec}\n"),
    )
    .unwrap();
    let child_msgs = client
        .get(format!(
            "{}/v1/sessions/current/children/other-child/messages",
            h.base_url
        ))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(child_msgs.status(), StatusCode::NOT_FOUND);

    let cancel_shell = client
        .delete(h.instance_url("/v1/shells/other-ws-sess?session_id=sess-test-1"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    let cancel_status = cancel_shell.status();
    let cancel_body: Value = cancel_shell.json().await.unwrap();
    assert_eq!(cancel_status, StatusCode::NOT_FOUND);
    assert_ne!(cancel_body["error"], "session not found in this workspace");

    std::fs::write(
        h._tmp.path().join("letcode.toml"),
        r#"config_version = 1
active_provider = "openai"

[server]
cors_origins = ["https://a.example", "https://b.example"]

[providers.openai]
protocol = "responses"
model = "gpt-5"

[providers.openai.endpoints]
base_url = "https://api.openai.com/v1"

[providers.openai.auth]
type = "bearer"
credential = "sk-initial"

[providers.openai.models.gpt-5]
"#,
    )
    .unwrap();
    let cfg: Value = client
        .get(format!("{}/v1/config", h.base_url))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cors_entry = cfg["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == json!(["server", "cors_origins"]))
        .expect("cors_origins entry");
    assert_eq!(cors_entry["kind"], "array");
    assert_eq!(
        cors_entry["edit_value"],
        "https://a.example, https://b.example"
    );
    assert_eq!(
        cors_entry["display"],
        "https://a.example, https://b.example"
    );
}

#[tokio::test]
async fn session_list_stays_available_after_closing_or_deleting_the_last_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let sessions_dir = tmp.path().join("sessions");
    let workspace_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    std::fs::create_dir_all(&workspace_dir).unwrap();

    let session_1_path = sessions_dir.join("sess-1.jsonl");
    let record = serde_json::to_string(&TranscriptRecord {
        session_id: "sess-1".into(),
        sequence: 2,
        timestamp_ms: 100,
        context_branch_id: None,
        event: TranscriptEvent::UserMessage {
            content: UserMessageContent::from("hello"),
        },
    })
    .unwrap();
    let workspace = serde_json::to_string(&workspace_record("sess-1", &workspace_dir)).unwrap();
    std::fs::write(&session_1_path, format!("{workspace}\n{record}\n")).unwrap();

    let manager = test_manager(&workspace_dir, &sessions_dir);
    let factory_manager = manager.clone();
    let spawned_handles: Arc<
        std::sync::Mutex<
            std::collections::HashMap<
                String,
                (
                    tokio::sync::mpsc::UnboundedReceiver<SessionEngineControl>,
                    SessionTransportEventSender,
                ),
            >,
        >,
    > = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let next_id = Arc::new(AtomicUsize::new(2));
    let handles_for_factory = spawned_handles.clone();
    let factory: SessionFactory = Arc::new(move |launch| {
        let session_id = match launch {
            SessionLaunch::Resume(id) => id,
            SessionLaunch::Create(_) => format!("sess-{}", next_id.fetch_add(1, Ordering::Relaxed)),
        };
        let projection = SessionEngineProjection {
            session_id: session_id.clone(),
            session_title: None,
            model_id: "openai/gpt-5".to_string(),
            model_label: "GPT-5".to_string(),
            permission_mode_label: "default".to_string(),
            fast_mode_tier: None,
            api_key_configured: true,
            fake_client: None,
            redact_enabled: false,
        };
        let (engine, ctrl_rx, event_tx) =
            SessionEngine::new_managed(factory_manager.clone(), projection.clone());
        handles_for_factory
            .lock()
            .unwrap()
            .insert(session_id, (ctrl_rx, event_tx));
        Ok(StartedSession {
            engine,
            projection,
            reasoning_effort: None,
            restored: None,
            models: Vec::new(),
        })
    });

    let token = concat!("web-test", "-token").to_string();
    let auth = Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap());
    let push = Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap());
    let initial = ServerInitialState {
        workspace_dir: workspace_dir.clone(),
        session_id: "sess-1".to_string(),
        session_title: Some("First".to_string()),
        model_id: "openai/gpt-5".to_string(),
        model_label: "GPT-5".to_string(),
        reasoning_effort: None,
        permission_mode: "default".to_string(),
        fast_mode_tier: None,
        fake_client: None,
        redact_enabled: false,
        skills: Vec::new(),
        models: Vec::new(),
    };
    let (engine1, _ctrl_rx1, _event_tx1) =
        SessionEngine::new_managed(manager, test_projection(&initial));
    let sessions = WebSessions::new(engine1, initial, push.clone(), Some(factory));
    let router = build_router(AppState {
        auth,
        sessions: sessions.clone(),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: tmp.path().join("letcode.toml"),
        web_enabled: false,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    let base_url = format!("http://{addr}");
    let client = reqwest::Client::new();

    let state_url = format!("{base_url}/v1/state");
    let events_url = format!("{base_url}/v1/events");
    let session_url = format!("{base_url}/v1/sessions/sess-1");
    let instance = sessions.bridge_for(None).unwrap().snapshot().instance_id;
    let mut list_stream = TestEventStream::new(
        client
            .get(&events_url)
            .bearer_auth(&token)
            .send()
            .await
            .unwrap(),
    );
    let initial = list_stream.next("session_list").await;
    assert_eq!(initial["sessions"][0]["active"], true);
    let detail = client
        .get(format!(
            "{events_url}?session_id=sess-1&instance_id={instance}"
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    let close_url = format!("{session_url}/close?instance_id={instance}");
    let close = client
        .post(&close_url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(close.status(), StatusCode::NO_CONTENT);
    assert!(session_1_path.exists());
    let change = list_stream.next("session_status_changed").await;
    assert_eq!(change["session_id"], "sess-1");
    assert_eq!(change["active"], false);
    assert_eq!(change["deleted"], false);
    tokio::time::timeout(Duration::from_secs(2), detail.text())
        .await
        .unwrap()
        .unwrap();
    let state = client
        .get(&state_url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(state.status(), StatusCode::NOT_FOUND);
    let history: Value = client
        .get(format!("{base_url}/v1/sessions"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(history["sessions"][0]["id"], "sess-1");
    assert_eq!(history["sessions"][0]["active"], false);

    let resumed = client
        .post(format!("{session_url}/resume"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(resumed.status(), StatusCode::OK);
    let stale = client
        .post(&close_url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let delete_resp = client
        .delete(&session_url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(delete_resp.status(), StatusCode::NO_CONTENT);
    assert!(!session_1_path.exists());
    assert_eq!(
        list_stream.next("session_status_changed").await["active"],
        true
    );
    assert_eq!(
        list_stream.next("session_status_changed").await["active"],
        false
    );
    let deleted = list_stream.next("session_status_changed").await;
    assert_eq!(deleted["session_id"], "sess-1");
    assert_eq!(deleted["deleted"], true);
    let state = client
        .get(&state_url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(state.status(), StatusCode::NOT_FOUND);

    let mut stream = TestEventStream::new(
        client
            .get(&events_url)
            .bearer_auth(&token)
            .send()
            .await
            .unwrap(),
    );
    assert_eq!(stream.next("session_list").await["sessions"], json!([]));
    let created = client
        .post(format!("{base_url}/v1/sessions"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let change = stream.next("session_status_changed").await;
    assert_eq!(change["session"]["id"], "sess-2");
    assert_eq!(change["active"], true);
    assert_eq!(change["session"]["is_empty_draft"], true);

    let list: Value = client
        .get(format!("{base_url}/v1/sessions?session_id=sess-2"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ids: Vec<&str> = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["sess-2"]);
    assert_eq!(list["sessions"][0]["is_empty_draft"], true);

    let events = spawned_handles
        .lock()
        .unwrap()
        .get("sess-2")
        .unwrap()
        .1
        .clone();
    events
        .send(SessionTransportEvent::SessionTitleUpdated {
            session_id: "sess-2".into(),
            title: "Named draft".into(),
        })
        .unwrap();
    let named = stream.next("session_status_changed").await;
    assert_eq!(named["session"]["title"], "Named draft");
    events.send(SessionTransportEvent::TurnStarted).unwrap();
    assert_eq!(
        stream.next("session_status_changed").await["status"],
        "running"
    );

    let busy_delete = client
        .delete(format!("{base_url}/v1/sessions/sess-2"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(busy_delete.status(), StatusCode::CONFLICT);
    let instance = sessions.bridge_for(None).unwrap().snapshot().instance_id;
    let close = client
        .post(format!(
            "{base_url}/v1/sessions/sess-2/close?instance_id={instance}"
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(close.status(), StatusCode::NO_CONTENT);
    assert!(sessions.bridge_for(None).is_err());
    assert_eq!(stream.next("session_status_changed").await["active"], false);
    let empty: Value = client
        .get(format!("{base_url}/v1/sessions"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty["sessions"], json!([]));
    sessions.shutdown();
    sessions.join().await;
    server_task.abort();
}

#[tokio::test]
async fn provider_models_resolve_unsaved_drafts_and_import_selection() {
    let seen_auth = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorder = seen_auth.clone();
    let upstream = Router::new().route(
        "/v1/models",
        axum::routing::get(move |headers: axum::http::HeaderMap| {
            let recorder = recorder.clone();
            async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                recorder.lock().unwrap().push(auth);
                axum::Json(json!({"object": "list", "data": [{"id": "alpha"}, {"id": "beta"}]}))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let upstream_task = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream).await;
    });

    let tmp = TempDir::new().unwrap();
    let token = "global-token".to_string();
    let path = tmp.path().join("letcode.toml");
    let original = format!(
        "config_version = 1\n[providers.local]\nbase_url = \"{base}\"\napi_key = \"stored-key\"\nmodel = \"m\"\n"
    );
    std::fs::write(&path, &original).unwrap();
    let router = build_global_router(GlobalState {
        auth: Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap()),
        push: Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap()),
        config_path: path.clone(),
        web_enabled: false,
        config_write: Arc::new(tokio::sync::Mutex::new(())),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let list = |draft: Value| {
        client
            .post(format!("{server}/v1/config/provider-models"))
            .bearer_auth(&token)
            .json(&draft)
            .send()
    };

    let existing: Value = list(json!({"name": "local", "base_url": base, "default_model": "m"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(existing["models"], json!([{"id": "alpha"}, {"id": "beta"}]));
    list(json!({"name": "fresh", "base_url": base, "default_model": "", "api_key": "draft-key"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        *seen_auth.lock().unwrap(),
        ["Bearer stored-key", "Bearer draft-key"]
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    client
        .patch(format!("{server}/v1/config"))
        .bearer_auth(&token)
        .json(&json!({
            "revision": config_revision(&client, &server, &token).await,
            "upsert_provider": {
                "name": "fresh",
                "base_url": base,
                "default_model": "beta",
                "api_key": "draft-key",
                "import_models": ["alpha", "beta"]
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let config = crate::configuration::AppConfig::load_from_path(&path).unwrap();
    let fresh = &config.providers["fresh"];
    assert_eq!(fresh.default_model, "beta");
    assert_eq!(fresh.models.keys().collect::<Vec<_>>(), ["alpha", "beta"]);

    for edit in [
        json!({"add_chatgpt":{"account":"test-account","model":"first"}}),
        json!({"upsert_provider":{
            "name":"chatgpt","base_url":"https://api.openai.com/v1",
            "default_model":"first","import_models":["first","org/second","org-second"]
        }}),
    ] {
        let mut patch = edit;
        patch["revision"] = json!(config_revision(&client, &server, &token).await);
        client
            .patch(format!("{server}/v1/config"))
            .bearer_auth(&token)
            .json(&patch)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let config = crate::configuration::AppConfig::load_from_path(&path).unwrap();
    let chatgpt = &config.runtime_catalog.providers["chatgpt"];
    assert_eq!(chatgpt.default_model, "first");
    assert_eq!(chatgpt.chatgpt.as_ref().unwrap().id, "test-account");
    assert_eq!(chatgpt.models.len(), 3);
    assert!(
        chatgpt
            .models
            .values()
            .any(|model| model.model_override == "org/second")
    );
    server_task.abort();
    upstream_task.abort();
}

#[tokio::test]
async fn config_batch_entries_update_together_and_validate_once() {
    let tmp = TempDir::new().unwrap();
    let token = "global-token".to_string();
    let path = tmp.path().join("letcode.toml");
    std::fs::write(
        &path,
        "config_version = 1\n[providers.local]\nbase_url = \"https://example.invalid/v1\"\napi_key = \"k\"\nmodel = \"m\"\n",
    )
    .unwrap();
    let router = build_global_router(GlobalState {
        auth: Arc::new(AuthManager::new(Some(token.clone()), Vec::new()).unwrap()),
        push: Arc::new(PushManager::load_or_create(tmp.path(), false, 5).unwrap()),
        config_path: path.clone(),
        web_enabled: false,
        config_write: Arc::new(tokio::sync::Mutex::new(())),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let patch = |payload: Value| {
        client
            .patch(format!("{base}/v1/config"))
            .bearer_auth(&token)
            .json(&payload)
            .send()
    };

    let revision = config_revision(&client, &base, &token).await;
    let missing = patch(json!({"submit_while_running": "queue"}))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let snapshot: Value = patch(json!({"revision": revision, "set_entries": [
        {"path": ["permissions", "mode"], "kind": "text", "value": "safe"},
        {"path": ["global", "retry", "max_attempts"], "kind": "integer", "value": "7"},
        {"path": ["subagents", "max_descendants"], "kind": "integer", "delete": true},
        {"path": ["subagents", "max_concurrent"], "kind": "integer", "value": "8"}
    ]}))
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    let document: toml::Value = toml::from_str(&saved).unwrap();
    assert_eq!(document["permissions"]["mode"].as_str(), Some("safe"));
    assert_eq!(
        document["global"]["retry"]["max_attempts"].as_integer(),
        Some(7)
    );
    assert_eq!(
        document["subagents"]["max_concurrent"].as_integer(),
        Some(8)
    );
    assert_eq!(
        snapshot["subagents_mode"], "expert",
        "reader keeps the derived mode"
    );

    let entries = snapshot["entries"].as_array().unwrap();
    let find = |path: &str| {
        entries
            .iter()
            .find(|entry| {
                entry["path"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(".")
                    == path
            })
            .cloned()
            .unwrap()
    };
    assert_eq!(find("permissions.mode")["display"], "safe");
    assert_eq!(find("permissions.mode")["is_default"], false);
    assert_eq!(find("global.retry.enabled")["is_default"], true);

    let stale = patch(json!({"revision": revision, "submit_while_running": "queue"}))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let body: Value = stale.json().await.unwrap();
    assert_eq!(body["error"]["code"], "conflict");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);

    let failed = patch(json!({"revision": snapshot["revision"], "set_entries": [
        {"path": ["global", "retry", "initial_delay_secs"], "kind": "integer", "value": "3"},
        {"path": ["global", "retry", "max_attempts"], "kind": "integer", "value": "0"}
    ]}))
    .await
    .unwrap();
    assert_eq!(failed.status(), StatusCode::BAD_REQUEST);
    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after, saved, "a rejected batch leaves the file untouched");

    let external = format!("# external edit\n{saved}");
    std::fs::write(&path, &external).unwrap();
    let stale = patch(json!({"revision": snapshot["revision"], "submit_while_running": "queue"}))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), external);

    server_task.abort();
}
