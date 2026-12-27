use super::*;
use crate::tool::ToolRegistry;
use std::fs;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use tokio::time::sleep;

impl McpServerStatus {
    pub(crate) fn online_for_test(count: usize) -> Self {
        Self::Online {
            tools: (0..count)
                .map(|index| McpToolCatalogEntry {
                    name: format!("mcp__test__tool_{index}"),
                    description: String::new(),
                })
                .collect(),
        }
    }
}

async fn discover_configured(
    config: &IndexMap<String, McpServerConfig>,
    dir: &Path,
) -> Vec<McpServerDiscovery> {
    let mut results = Vec::new();
    discover_servers(config.clone(), dir, |entry| results.push(entry)).await;
    results
}

#[tokio::test]
async fn discovery_reports_the_server_startup_error() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let command = dir.path().join("missing-mcp-server").display().to_string();
    let config = IndexMap::from([(
        "search".into(),
        McpServerConfig {
            enabled: true,
            timeout_ms: 1_000,
            transport: McpTransportConfig::Local(McpLocalServerConfig {
                command: vec![command.clone()],
                environment: IndexMap::new(),
            }),
        },
    )]);

    let discovered = discover_configured(&config, dir.path()).await;
    let McpServerStatus::Offline { message } = &discovered[0].server.status else {
        panic!("a missing server command must be reported as offline");
    };
    assert!(
        message.contains("failed to start MCP server command"),
        "{message}"
    );
    assert!(message.contains(&command), "{message}");
    assert!(discovered[0].tools.is_empty());
}

#[tokio::test]
async fn mcp_read_only_hint_controls_scope_and_permission_class() {
    let server = McpLocalServerConfig {
        command: vec!["server".into()],
        environment: IndexMap::new(),
    };
    let mut registry = ToolRegistry::new();
    for tool in [
        json!({"name": "lookup", "annotations": {"readOnlyHint": true}}),
        json!({"name": "click"}),
        json!({"name": "submit", "annotations": {"readOnlyHint": false}}),
    ] {
        let discovered = discovered_tool_from_value("web", &tool).expect("tool parses");
        let tool = McpTool::from_discovered(
            "web",
            McpSession::new(
                McpTransportConfig::Local(server.clone()),
                5_000,
                Path::new("."),
            ),
            discovered,
        )
        .expect("tool maps");
        registry.try_register(tool).expect("tool registers");
    }

    assert_eq!(
        registry.permission_class("mcp__web__lookup"),
        ToolPermissionClass::Read
    );
    for name in ["mcp__web__click", "mcp__web__submit"] {
        assert_eq!(
            registry.permission_class(name),
            ToolPermissionClass::Unknown
        );
    }

    let read_only = registry.scoped(crate::tool::ToolScope::ReadOnlyExplorer);
    let names = read_only
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["mcp__web__lookup".to_string()]);
}

#[tokio::test]
async fn mcp_names_keep_builtin_tools_and_delegations_distinct() {
    let server = McpLocalServerConfig {
        command: vec!["server".into()],
        environment: IndexMap::new(),
    };
    let mut registry = ToolRegistry::default_tools();

    for (server_name, tool_name) in [("memory", "read"), ("agent", "send"), ("fs", "read")] {
        let tool = McpTool::from_discovered(
            server_name,
            McpSession::new(
                McpTransportConfig::Local(server.clone()),
                5_000,
                Path::new("."),
            ),
            DiscoveredTool {
                name: tool_name.into(),
                description: "name probe".into(),
                input_schema: json!({"type": "object"}),
                read_only: false,
            },
        )
        .expect("MCP tool should map before registration");
        let name = tool.name().to_string();

        assert_eq!(name, format!("mcp__{server_name}__{tool_name}"));
        assert_eq!(tool.catalog_entry().name, name);
        registry
            .try_register(tool)
            .expect("MCP tool registers under its prefixed name");
        assert_eq!(
            registry.permission_class(&name),
            ToolPermissionClass::Unknown
        );
        assert!(
            registry
                .specs()
                .iter()
                .any(|spec| { spec.name == name && spec.origin == crate::tool::ToolOrigin::Mcp })
        );
    }
}

#[cfg(unix)]
fn fake_local_server(name: &str, body: &str) -> (McpLocalServerConfig, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "letcode-mcp-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("temp dir should be created");
    let script = dir.join("server.sh");
    fs::write(&script, format!("#!/bin/sh\n{body}")).expect("script should be written");
    let mut permissions = fs::metadata(&script)
        .expect("metadata should load")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("permissions should be set");
    (
        McpLocalServerConfig {
            command: vec![script.to_string_lossy().to_string()],
            environment: IndexMap::new(),
        },
        dir,
    )
}

#[cfg(unix)]
fn stateful_server() -> (McpLocalServerConfig, PathBuf) {
    fake_local_server(
        "session-reuse",
        r#"
echo opened >> "$0.trace"
count=0
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"bump","inputSchema":{"type":"object"}}]}}\n' "$id"
      ;;
    *'"method":"tools/call"'*)
      count=$((count + 1))
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$count"
      ;;
  esac
done
echo closed >> "$0.trace"
"#,
    )
}

#[cfg(unix)]
#[tokio::test]
async fn local_stdio_tool_calls_reuse_one_session() {
    let (server, dir) = stateful_server();
    let session = McpSession::new(McpTransportConfig::Local(server), 5_000, &dir);

    let first = session
        .request("tools/call", json!({"name": "bump", "arguments": {}}))
        .await
        .expect("first call should succeed");
    let second = session
        .request("tools/call", json!({"name": "bump", "arguments": {}}))
        .await
        .expect("second call should succeed");

    assert_eq!(first["content"][0]["text"], "1");
    assert_eq!(second["content"][0]["text"], "2");
    session.shutdown().await;
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn session_replacement_reopens_mcp_only_after_the_target_is_ready() {
    use crate::agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory};
    use crate::configuration::{AppConfig, ConfigUpdate, Configuration, ModelRoute};
    use crate::session::engine::SessionEngineCommand;
    use crate::session::{
        SessionCommand, SessionEngine, SessionResumeSource, SessionTransportEvent as Event,
        TranscriptRecorder,
    };

    async fn next(events: &mut tokio::sync::mpsc::UnboundedReceiver<Event>) -> Event {
        loop {
            match events.recv().await.unwrap() {
                event @ (Event::SessionResumed { .. }
                | Event::SessionStarted { .. }
                | Event::Error(_)
                | Event::McpToolsDiscovered(_)) => return event,
                Event::McpDiagnostic(notice) => panic!("{}", notice.message),
                _ => {}
            }
        }
    }

    let (server, dir) = stateful_server();
    let trace = dir.join("server.sh.trace");
    let config_path = dir.join("letcode.toml");
    fs::write(
        &config_path,
        format!(
            r#"
config_version = 1
active_provider = "test"
[global]
redact = false
[mcp.local.local]
command = {}
[providers.test]
protocol = "responses"
model = "model"
[providers.test.auth]
type = "bearer"
credential = "test-key"
[providers.test.endpoints]
base_url = "http://127.0.0.1:1"
[providers.test.models.model.capabilities]
tools = true
"#,
            json!(server.command)
        ),
    )
    .unwrap();
    timeout(Duration::from_secs(15), async {
        let mut config = AppConfig::load_from_path(&config_path).unwrap();
        let settings = crate::session_engine_config(&config, Default::default(), String::new(), Vec::new());
        let snapshot = Configuration::watch(config.clone()).unwrap().snapshot();
        let mut source = TranscriptRecorder::create(&config.global.sessions_dir).unwrap();
        source.record_session_started("test/model").unwrap();
        source.record_user_message("original").unwrap();
        source.record_assistant_message("done").unwrap();
        let mut target = TranscriptRecorder::create(&config.global.sessions_dir).unwrap();
        target.record_session_started("test/model").unwrap();
        target.record_user_message("target").unwrap();
        target.record_assistant_message("done").unwrap();
        let target_id = target.session_id().to_owned();
        let transcript = Arc::new(std::sync::Mutex::new(source));
        let route = ModelRoute::new("test", "model");
        let factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
            config.providers.clone(), config.global.retry.clone(), config.runtime_catalog.clone(),
        ));
        let mut agent = Agent::new("model", 1, 1);
        agent.apply_prepared_route(factory.prepare_route(route).unwrap());
        agent.set_tool_parallelism([("mcp__local__bump".into(), crate::tool::ToolParallelism::Parallel)]).unwrap();
        agent.set_primary_route_factory(factory);
        crate::configure_agent_runtime_snapshot_provider(&mut agent, &transcript);
        let (mut engine, projection) = SessionEngine::start(agent, transcript, "model".into(), settings, &snapshot).unwrap();
        let ingress = engine.take_ingress();
        let mut events = engine.take_event_egress().into_receiver();
        let online = |event| matches!(event, Event::McpToolsDiscovered(entries)
            if matches!(entries.as_slice(), [McpServerCatalogEntry { status: McpServerStatus::Online { tools }, .. }] if tools.len() == 1));
        loop {
            match events.recv().await.unwrap() {
                Event::McpDiagnostic(notice) => {
                    assert!(notice.message.contains("mcp__local__bump"));
                    break;
                }
                Event::Error(error) => panic!("{}", error.message),
                _ => {}
            }
        }
        let Event::McpToolsDiscovered(servers) = next(&mut events).await else {
            panic!("expected the first discovery");
        };
        assert!(servers[0].status.tools().is_empty());
        ingress.submit_transitional(SessionEngineCommand::ConfigUpdate(ConfigUpdate::Snapshot(Arc::new(config.clone())))).unwrap();
        assert!(online(next(&mut events).await));
        ingress.submit(SessionCommand::ResumeSession(projection.session_id)).unwrap();
        assert!(matches!(next(&mut events).await, Event::SessionResumed { source: SessionResumeSource::Current { .. }, .. }));
        ingress.submit(SessionCommand::ResumeSession(target_id.clone())).unwrap();
        assert!(matches!(next(&mut events).await, Event::Error(_)));
        assert_eq!(fs::read_to_string(&trace).unwrap(), "opened\n");
        drop(target);
        ingress.submit(SessionCommand::ResumeSession(target_id)).unwrap();
        let Event::SessionResumed { source: SessionResumeSource::Loaded, token_usage: Some(usage), .. } = next(&mut events).await else {
            panic!("expected the prepared session")
        };
        assert!(usage.prompt_composition.iter().all(|entry| entry.category != "tools_mcp"));
        assert!(online(next(&mut events).await));
        assert_eq!(fs::read_to_string(&trace).unwrap(), "opened\nclosed\nopened\n");
        config.mcp.clear();
        ingress.submit_transitional(SessionEngineCommand::ConfigUpdate(ConfigUpdate::Snapshot(Arc::new(config)))).unwrap();
        ingress.submit(SessionCommand::NewSession).unwrap();
        assert!(matches!(next(&mut events).await, Event::SessionStarted { .. }));
        assert!(matches!(next(&mut events).await, Event::McpToolsDiscovered(servers) if servers.is_empty()));
        assert_eq!(fs::read_to_string(&trace).unwrap(), "opened\nclosed\nopened\nclosed\n");
        ingress.shutdown().unwrap();
        engine.join().await.unwrap();
    }).await.expect("MCP replacement timed out");
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn local_stdio_session_reconnects_after_the_server_exits() {
    let (server, dir) = fake_local_server(
        "session-reconnect",
        r#"
IFS= read -r workspace < workspace || exit 1
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"probe","inputSchema":{"type":"object"}}]}}\n' "$id"
      ;;
    *'"method":"tools/call"'*)
      case "$line" in
        *'"die":true'*) exit 0 ;;
        *'"name":"probe"'*) ;;
        *) exit 1 ;;
      esac
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$workspace"
      ;;
  esac
done
"#,
    );
    let config = IndexMap::from([(
        "local".into(),
        McpServerConfig {
            enabled: true,
            timeout_ms: 5_000,
            transport: McpTransportConfig::Local(server),
        },
    )]);
    let [first, second] = ["first", "second"].map(|name| {
        let root = dir.join(name);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("workspace"), format!("{name}\n")).unwrap();
        root
    });
    let (left, right) = tokio::join!(
        discover_configured(&config, &first),
        discover_configured(&config, &second),
    );
    for (discovery, expected) in [(&left[0], "first"), (&right[0], "second")] {
        let session = discovery
            .session
            .as_ref()
            .expect("connected during discovery");
        let tool = &discovery.tools[0];
        assert_eq!(tool.name(), "mcp__local__probe");
        let initial = tool.execute(json!({})).await.unwrap();
        assert_eq!(initial["content"][0]["text"], expected);
        let error = session
            .request(
                "tools/call",
                json!({"name": "probe", "arguments": {"die": true}}),
            )
            .await
            .expect_err("a call whose server exits must fail");
        assert!(
            error.to_string().contains("closed stdout"),
            "unexpected error: {error}"
        );
        let recovered = tool
            .execute(json!({}))
            .await
            .expect("the next call should reconnect");
        assert_eq!(recovered["content"][0]["text"], expected);
        session.shutdown().await;
    }
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
async fn wait_for_process_exit(pid: i32) {
    timeout(Duration::from_secs(2), async {
        loop {
            let alive = unsafe { libc::kill(pid, 0) == 0 };
            if !alive {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for process {pid} to exit"));
}

#[tokio::test]
async fn remote_http_negotiates_protocol_before_sending_version_header() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        timeout(Duration::from_secs(10), async {
            for method in ["initialize", "notifications/initialized", "tools/list"] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("POST /mcp HTTP/1.1"));
                let mut length = 0;
                let mut versions = Vec::new();
                let mut session_id = None;
                loop {
                    line.clear();
                    assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    let (name, value) = line.trim_end().split_once(':').unwrap();
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse::<usize>().unwrap();
                    } else if name.eq_ignore_ascii_case("mcp-protocol-version") {
                        versions.push(value.trim().to_string());
                    } else if name.eq_ignore_ascii_case("mcp-session-id") {
                        session_id = Some(value.trim().to_string());
                    }
                }
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["method"], method);
                let (status, body) = if method == "initialize" {
                    assert!(versions.is_empty(), "unnegotiated header: {versions:?}");
                    assert!(session_id.is_none());
                    assert_eq!(request["params"]["protocolVersion"], MCP_PROTOCOL_VERSION);
                    (
                        "200 OK",
                        json!({
                            "jsonrpc": "2.0", "id": request["id"],
                            "result": {
                                "protocolVersion": "2025-11-25",
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "test", "version": "1"}
                            }
                        }).to_string(),
                    )
                } else {
                    assert_eq!(versions, ["2025-11-25"]);
                    assert_eq!(session_id.as_deref(), Some("test-session"));
                    if method == "notifications/initialized" {
                        assert!(request.get("id").is_none());
                        ("202 Accepted", String::new())
                    } else {
                        (
                            "200 OK",
                            json!({
                                "jsonrpc": "2.0", "id": request["id"],
                                "result": {"tools": [{
                                    "name": "probe", "inputSchema": {"type": "object"}
                                }]}
                            }).to_string(),
                        )
                    }
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nMcp-Session-Id: test-session\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.get_mut().write_all(response.as_bytes()).await.unwrap();
            }
        })
        .await
        .expect("mock MCP server timed out");
    });
    let session = McpSession::new(
        McpTransportConfig::Remote(McpRemoteServerConfig {
            url,
            headers: IndexMap::new(),
            oauth: false,
        }),
        5_000,
        Path::new("."),
    );
    let result = list_tools("test", &session).await;
    server.await.unwrap();
    let tools = result.expect("discovery should negotiate the protocol version");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "probe");
    session.shutdown().await;
}

#[tokio::test]
async fn remote_http_returns_matching_response_while_sse_stream_stays_open() {
    use axum::response::sse::{Event, Sse};
    use axum::{Json, Router, routing::post};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = McpRemoteServerConfig {
        url: format!("http://{}/mcp", listener.local_addr().unwrap()),
        headers: IndexMap::new(),
        oauth: false,
    };
    let app = Router::new().route(
        "/mcp",
        post(|Json(request): Json<Value>| async move {
            let messages = [
                json!({"jsonrpc": "2.0", "id": 999, "result": {}}),
                json!({"jsonrpc": "2.0", "id": request["id"], "method": "ping"}),
                json!({"jsonrpc": "2.0", "id": request["id"], "result": {"tools": []}}),
            ];
            let events = stream::iter(messages).map(|msg| Event::default().json_data(msg));
            Sse::new(events.chain(stream::pending()))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut session = RemoteMcpSession::new(&config, 5_000).unwrap();
    let result = session.request("tools/list", json!({})).await;
    server.abort();
    assert_eq!(result.unwrap(), json!({"tools": []}));
}

#[tokio::test]
#[ignore = "requires an explicitly supplied MCP_TEST_URL; only discovers tools"]
async fn remote_http_live_tool_discovery() {
    let url = std::env::var("MCP_TEST_URL").expect("set MCP_TEST_URL to the test server");
    let (session, tools) = discover_server_tools(
        "live-test".into(),
        McpServerConfig {
            enabled: true,
            timeout_ms: 10_000,
            transport: McpTransportConfig::Remote(McpRemoteServerConfig {
                url,
                headers: IndexMap::new(),
                oauth: false,
            }),
        },
        Path::new("."),
    )
    .await
    .expect("live MCP discovery should succeed");
    assert!(!tools.is_empty());
    println!("Discovered {} tools", tools.len());
    session.shutdown().await;
}

#[test]
fn format_mcp_tool_result_preserves_structured_content_when_present() {
    let result = json!({
        "content": [{"type": "text", "text": "ok"}],
        "structuredContent": {"count": 2},
    });
    assert_eq!(
        format_mcp_tool_result("srv", "list", &result),
        json!({
            "server": "srv",
            "tool": "list",
            "content": [{"type": "text", "text": "ok"}],
            "structuredContent": {"count": 2},
        })
    );
}

#[test]
fn format_mcp_tool_result_omits_null_or_missing_structured_content() {
    let missing = json!({"content": []});
    assert!(
        format_mcp_tool_result("srv", "list", &missing)
            .get("structuredContent")
            .is_none()
    );

    let null_val = json!({"content": [], "structuredContent": null});
    assert!(
        format_mcp_tool_result("srv", "list", &null_val)
            .get("structuredContent")
            .is_none()
    );
}
