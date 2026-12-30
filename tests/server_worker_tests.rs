use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, ChildStdout, Command};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const TOKEN: &str = "fixture-token";
const PROVIDER_CREDENTIAL: &str = "fixture-credential";
const READ_PATH: &str = "fixture.txt";
const SECOND_READ_PATH: &str = "fixture2.txt";
const ALPHA_PROMPT: &str = "Read fixture.txt and report the result. alpha-workspace";
const BETA_PROMPT: &str = "Read fixture.txt and report the result. beta-workspace";
const BETA_SECOND_PROMPT: &str = "Read fixture2.txt and report the result. beta-second-turn";
const ALPHA_CONTENT: &str = "alpha-worker-fixture-7291\n";
const BETA_CONTENT: &str = "beta-worker-fixture-3814\n";
const BETA_SECOND_CONTENT: &str = "beta-second-turn-fixture-5502\n";
const READ_CALL: &str = "read-fixture-call";
const WRITE_PROMPT: &str = "Write the approved fixture.";
const WRITE_CALL: &str = "write-fixture-call";
const WRITE_PATH: &str = "approved.txt";
const ASSISTANT_PREFIX: &str = "workspace-read-result: ";
const BANNER_TIMEOUT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const TURN_TIMEOUT: Duration = Duration::from_secs(40);
const MAX_BYTES: usize = 2 * 1024 * 1024;

type Requests = Arc<Mutex<Vec<Value>>>;
type Errors = Arc<Mutex<Vec<String>>>;

struct Sandbox {
    _root: TempDir,
    home: PathBuf,
    config: PathBuf,
    sessions: PathBuf,
    temp: PathBuf,
    cwd: PathBuf,
    alpha: PathBuf,
    beta: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = home.join(".config/letcode/letcode.toml");
        let sessions = root.path().join("sessions");
        let temp = root.path().join("tmp");
        let cwd = root.path().join("cwd");
        let alpha = root.path().join("alpha");
        let beta = root.path().join("beta");
        for path in [
            &home,
            config.parent().unwrap(),
            &sessions,
            &temp,
            &cwd,
            &alpha,
            &beta,
        ] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::fs::write(alpha.join(READ_PATH), ALPHA_CONTENT).unwrap();
        std::fs::write(beta.join(READ_PATH), BETA_CONTENT).unwrap();
        std::fs::write(beta.join(SECOND_READ_PATH), BETA_SECOND_CONTENT).unwrap();
        Self {
            _root: root,
            home,
            config,
            sessions,
            temp,
            cwd,
            alpha,
            beta,
        }
    }

    fn configure(&self, address: SocketAddr) {
        let config = format!(
            r#"config_version = 1
active_provider = "local"

[global]
sessions_dir = {sessions}
log_file = {log}
redact = false
max_iterations = 6
max_tool_calls = 4

[global.retry]
enabled = false

[permissions]
mode = "yolo"

[mcp.docs]
enabled = false
[mcp.docs.local]
command = [{missing_server}]

[providers.local]
protocol = "responses"
model = "fixture-model"

[providers.local.auth]
type = "bearer"
credential = {credential}

[providers.local.endpoints]
base_url = "http://{address}/v1"

[providers.local.models.fixture-model.capabilities]
tools = true

[providers.secondary]
auth.type = "none"
protocol = "responses"
model = "session-model"
base_url = "http://{address}/v1"

[providers.secondary.models.session-model.capabilities]
reasoning = true
service_tier = true

[providers.secondary.models.session-model.generation]
reasoning_effort = "low"
reasoning_efforts = ["low", "deep"]
"#,
            sessions = json!(self.sessions.to_str().unwrap()),
            log = json!(self.home.join("letcode.log").to_str().unwrap()),
            credential = json!(PROVIDER_CREDENTIAL),
            missing_server = json!(self.home.join("missing-mcp")),
        );
        std::fs::write(&self.config, config).unwrap();
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_letcode"));
        command.env_clear();
        for key in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "SystemDrive",
            "COMSPEC",
            "PATHEXT",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_CACHE_HOME", self.home.join(".cache"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("XDG_STATE_HOME", self.home.join(".local/state"))
            .env("APPDATA", self.home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", self.home.join("AppData/Local"))
            .env("TEMP", &self.temp)
            .env("TMP", &self.temp)
            .env("TMPDIR", &self.temp)
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }
}

struct Supervisor {
    child: Child,
    address: SocketAddr,
}

impl Supervisor {
    async fn start(sandbox: &Sandbox) -> Self {
        let mut child = sandbox
            .command()
            .args(["serve", "--bind", "127.0.0.1:0", "--token", TOKEN])
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let stderr_state = Arc::new(Mutex::new(Vec::new()));
        let _stderr_task = tokio::spawn(drain_stderr(
            child.stderr.take().unwrap(),
            stderr_state.clone(),
        ));
        let address = timeout(BANNER_TIMEOUT, read_banner(&mut stdout, &stderr_state))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "supervisor did not print its banner; stderr={}",
                    String::from_utf8_lossy(&stderr_state.lock().unwrap())
                )
            })
            .unwrap_or_else(|error| panic!("{error}"));
        let _stdout_task = tokio::spawn(async move {
            let mut line = String::new();
            loop {
                line.clear();
                if stdout.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
            }
        });
        Self { child, address }
    }

    async fn terminate(mut self) {
        assert!(self.child.try_wait().expect("supervisor status").is_none());
        #[cfg(unix)]
        {
            let pid = self.child.id().expect("running supervisor PID");
            let result = unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            assert_eq!(
                result,
                0,
                "failed to signal supervisor: {}",
                std::io::Error::last_os_error()
            );
            let status = timeout(Duration::from_secs(15), self.child.wait())
                .await
                .expect("supervisor shutdown timed out")
                .expect("wait for supervisor shutdown");
            assert!(status.success(), "supervisor shutdown failed: {status}");
        }
        #[cfg(not(unix))]
        {
            self.child.start_kill().expect("kill supervisor");
            timeout(Duration::from_secs(15), self.child.wait())
                .await
                .expect("supervisor cleanup timed out")
                .expect("wait for supervisor cleanup");
        }
    }
}

async fn read_banner(
    stdout: &mut BufReader<ChildStdout>,
    stderr: &Arc<Mutex<Vec<u8>>>,
) -> Result<SocketAddr, String> {
    loop {
        let mut line = String::new();
        let read = stdout
            .read_line(&mut line)
            .await
            .map_err(|error| format!("failed to read supervisor stdout: {error}"))?;
        if read == 0 {
            return Err(format!(
                "supervisor exited before reporting its address; stderr={}",
                String::from_utf8_lossy(&stderr.lock().unwrap())
            ));
        }
        if let Some((_, address)) = line
            .strip_prefix("letcode serve ")
            .and_then(|banner| banner.rsplit_once(" http://"))
        {
            let address = address.trim();
            return SocketAddr::from_str(address)
                .map_err(|error| format!("invalid supervisor address {address:?}: {error}"));
        }
    }
}

async fn drain_stderr(mut stderr: tokio::process::ChildStderr, captured: Arc<Mutex<Vec<u8>>>) {
    let mut buffer = [0u8; 4096];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let mut captured = captured.lock().unwrap();
                if captured.len() < MAX_BYTES {
                    captured.extend_from_slice(&buffer[..read]);
                }
            }
        }
    }
}

async fn http(
    address: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Vec<u8>) {
    let body = body.map(Value::to_string).unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let raw = timeout(IO_TIMEOUT, async {
        let mut stream = TcpStream::connect(address).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await?;
        Ok::<_, std::io::Error>(raw)
    })
    .await
    .unwrap_or_else(|_| panic!("{method} {path} exceeded {IO_TIMEOUT:?}"))
    .unwrap_or_else(|error| panic!("{method} {path} failed: {error}"));
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> (u16, Vec<u8>) {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("malformed HTTP response: {}", String::from_utf8_lossy(raw)));
    let head = String::from_utf8_lossy(&raw[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|status| status.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("malformed HTTP status line: {head}"));
    let body = &raw[split + 4..];
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    let body = if chunked {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    (status, body)
}

fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::new();
    while let Some(end) = body.windows(2).position(|window| window == b"\r\n") {
        let size_text = String::from_utf8_lossy(&body[..end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .unwrap_or_else(|error| panic!("invalid chunk size {size_text:?}: {error}"));
        body = &body[end + 2..];
        if size == 0 {
            break;
        }
        if body.len() < size {
            decoded.extend_from_slice(body);
            break;
        }
        decoded.extend_from_slice(&body[..size]);
        body = &body[size..];
        if body.starts_with(b"\r\n") {
            body = &body[2..];
        }
    }
    decoded
}

fn json_body(body: &[u8], context: &str) -> Value {
    serde_json::from_slice(body).unwrap_or_else(|error| {
        panic!(
            "{context}: invalid JSON ({error}): {}",
            String::from_utf8_lossy(body)
        )
    })
}

fn expect_status(actual: u16, expected: u16, context: &str, body: &[u8]) {
    assert_eq!(
        actual,
        expected,
        "{context}: body={}",
        String::from_utf8_lossy(body)
    );
}

async fn open_workspace(supervisor: &Supervisor, path: &std::path::Path) -> String {
    let body = json!({ "path": path.to_str().unwrap() });
    let (status, body) = http(supervisor.address, "POST", "/v1/workspaces", Some(&body)).await;
    expect_status(status, 200, "open workspace", &body);
    let view = json_body(&body, "open workspace");
    assert_eq!(view["status"], "running", "workspace did not start: {view}");
    view["id"].as_str().unwrap().to_string()
}

async fn workspace_state(supervisor: &Supervisor, workspace: &str) -> Value {
    let path = format!("/w/{workspace}/v1/state");
    let (status, body) = http(supervisor.address, "GET", &path, None).await;
    expect_status(status, 200, "workspace state", &body);
    json_body(&body, "workspace state")
}

async fn submit_prompt(
    supervisor: &Supervisor,
    workspace: &str,
    session: &str,
    instance_id: &str,
    submission: &str,
    text: &str,
) {
    let path = format!("/w/{workspace}/v1/prompts?instance_id={instance_id}");
    let body = json!({
        "submission_id": submission,
        "session_id": session,
        "text": text,
    });
    let (status, body) = http(supervisor.address, "POST", &path, Some(&body)).await;
    expect_status(status, 202, "submit prompt", &body);
}

async fn request_write(
    supervisor: &Supervisor,
    workspace: &str,
    session: &str,
    instance: &str,
) -> String {
    let (status, body) = http(
        supervisor.address,
        "PATCH",
        &format!("/w/{workspace}/v1/settings?session_id={session}&instance_id={instance}"),
        Some(&json!({"permission_mode": "default"})),
    )
    .await;
    expect_status(status, 202, "request approval for writes", &body);
    submit_prompt(
        supervisor,
        workspace,
        session,
        instance,
        &format!("write-{instance}"),
        WRITE_PROMPT,
    )
    .await;
    timeout(TURN_TIMEOUT, async {
        loop {
            let state = workspace_state(supervisor, workspace).await;
            let pending = &state["pending_permissions"][0];
            if let Some(id) = pending["request_id"].as_str() {
                assert_eq!(pending["call_id"], WRITE_CALL);
                return id.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("waiting for write approval")
}

async fn wait_for_message(
    supervisor: &Supervisor,
    workspace: &str,
    session: &str,
    marker: &str,
) -> String {
    let path = format!("/w/{workspace}/v1/sessions/{session}/messages?limit=200");
    timeout(TURN_TIMEOUT, async {
        loop {
            let (status, body) = http(supervisor.address, "GET", &path, None).await;
            if status == 200 {
                let text = String::from_utf8_lossy(&body).to_string();
                if text.contains(&format!("{ASSISTANT_PREFIX}{}", marker.trim_end())) {
                    return text;
                }
            } else if status != 404 {
                panic!(
                    "session messages failed with {status}: {}",
                    String::from_utf8_lossy(&body)
                );
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {marker:?}"))
}

async fn assert_sse_connected(
    supervisor: &Supervisor,
    workspace: &str,
    session: &str,
    instance_id: &str,
) {
    let path = format!("/w/{workspace}/v1/events?session_id={session}&instance_id={instance_id}");
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {TOKEN}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n",
        supervisor.address
    );
    let raw = timeout(IO_TIMEOUT, async {
        let mut stream = TcpStream::connect(supervisor.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let read = stream.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..read]);
            if String::from_utf8_lossy(&raw).contains("event: connected") {
                break;
            }
        }
        raw
    })
    .await
    .unwrap_or_else(|_| panic!("SSE connection exceeded {IO_TIMEOUT:?}"));
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.contains("HTTP/1.1 200"),
        "SSE did not return 200: {text}"
    );
    let list = text
        .find("event: session_list")
        .expect("initial session list");
    let connected = text.find("event: connected").expect("detail subscription");
    assert!(list < connected, "{text}");
}

struct ModelServer {
    address: SocketAddr,
    requests: Requests,
    errors: Errors,
    task: JoinHandle<()>,
}

impl ModelServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests: Requests = Arc::new(Mutex::new(Vec::new()));
        let errors: Errors = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let failures = errors.clone();
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        failures
                            .lock()
                            .unwrap()
                            .push(format!("model listener failed: {error}"));
                        break;
                    }
                };
                let requests = seen.clone();
                let failures = failures.clone();
                tokio::spawn(async move {
                    match timeout(IO_TIMEOUT, serve_model(stream, &requests)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => failures.lock().unwrap().push(error),
                        Err(_) => failures
                            .lock()
                            .unwrap()
                            .push("model connection timed out".to_string()),
                    }
                });
            }
        });
        Self {
            address,
            requests,
            errors,
            task,
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    fn assert_clean(&self) {
        let errors = self.errors.lock().unwrap();
        assert!(
            errors.is_empty(),
            "model stub errors: {errors:?}; requests={:#?}",
            self.requests.lock().unwrap()
        );
    }
}

impl Drop for ModelServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_model(mut stream: TcpStream, requests: &Requests) -> Result<(), String> {
    let (request, _) = read_request(&mut stream).await?;
    requests.lock().unwrap().push(request.clone());
    let (status, content_type, body) = model_response(&request)?;
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    stream.shutdown().await.map_err(|error| error.to_string())
}

async fn read_request(stream: &mut TcpStream) -> Result<(Value, Vec<u8>), String> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let (header_end, content_length) = loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("request ended before headers".into());
        }
        bytes.extend_from_slice(&chunk[..read]);
        if bytes.len() > MAX_BYTES {
            return Err("request limit exceeded".into());
        }
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&bytes[..end]).map_err(|error| error.to_string())?;
            let request_line = headers.lines().next().ok_or("missing request line")?;
            let parts: Vec<_> = request_line.split_whitespace().collect();
            if parts.len() != 3
                || parts[0] != "POST"
                || parts[1].split('?').next() != Some("/v1/responses")
                || parts[2] != "HTTP/1.1"
            {
                return Err(format!("unexpected request target: {request_line}"));
            }
            let expected = format!("authorization: Bearer {}", PROVIDER_CREDENTIAL);
            if !headers
                .lines()
                .any(|line| line.eq_ignore_ascii_case(&expected))
            {
                return Err("missing dummy provider credential".into());
            }
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>())
                })
                .ok_or("missing content length")?
                .map_err(|error| error.to_string())?;
            if length > MAX_BYTES {
                return Err("request body limit exceeded".into());
            }
            break (end + 4, length);
        }
    };
    while bytes.len() < header_end + content_length {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("request ended before body".into());
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    let request = serde_json::from_slice(&bytes[header_end..header_end + content_length])
        .map_err(|error| error.to_string())?;
    Ok((request, bytes))
}

fn model_response(request: &Value) -> Result<(&'static str, &'static str, String), String> {
    let output = if !has_tools(request) {
        message("Workspace session")
    } else if let Some(content) = tool_content(request)? {
        message(&format!("{ASSISTANT_PREFIX}{content}"))
    } else if latest_user_text(request).contains(WRITE_PROMPT) {
        function_call(
            WRITE_CALL,
            "fs__write",
            json!({"path": WRITE_PATH, "content": "approved"}),
        )
    } else {
        let path = if latest_user_text(request).contains(SECOND_READ_PATH) {
            SECOND_READ_PATH
        } else {
            READ_PATH
        };
        function_call(
            READ_CALL,
            "fs__read",
            json!({ "path": path, "offset": 1, "limit": 20 }),
        )
    };
    let response = json!({
        "id": "resp_fixture",
        "status": "completed",
        "output": [output],
        "usage": { "input_tokens": 50, "output_tokens": 10, "total_tokens": 60 },
    });
    if request["stream"] == true {
        let mut events = Vec::new();
        if output["type"] == "function_call" {
            events.push(json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": output,
            }));
            events.push(json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": output,
            }));
        } else {
            events.push(json!({
                "type": "response.output_text.delta",
                "delta": output["content"][0]["text"],
            }));
        }
        events.push(json!({
            "type": "response.completed",
            "response": response,
        }));
        let body = events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect::<String>();
        Ok(("200 OK", "text/event-stream", body))
    } else {
        Ok(("200 OK", "application/json", response.to_string()))
    }
}

fn has_tools(request: &Value) -> bool {
    request["tools"]
        .as_array()
        .is_some_and(|tools| !tools.is_empty())
}

fn latest_user_text(request: &Value) -> String {
    let Some(input) = request["input"].as_array() else {
        return String::new();
    };
    let Some(user) = input.iter().rfind(|item| item["role"] == "user") else {
        return String::new();
    };
    user["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_content(request: &Value) -> Result<Option<String>, String> {
    let Some(input) = request["input"].as_array() else {
        return Ok(None);
    };
    let Some(user_index) = input.iter().rposition(|item| item["role"] == "user") else {
        return Ok(None);
    };
    let Some(output) = input[user_index + 1..]
        .iter()
        .rev()
        .find(|item| item["type"] == "function_call_output")
    else {
        return Ok(None);
    };
    let raw = output["output"]
        .as_str()
        .ok_or_else(|| format!("tool output is not a string: {output}"))?;
    let result: Value =
        serde_json::from_str(raw).map_err(|error| format!("tool output JSON: {error}: {raw}"))?;
    if result["ok"] != true {
        return Err(format!("tool failed: {result}"));
    }
    if output["call_id"] == WRITE_CALL {
        return Ok(Some(WRITE_PATH.to_owned()));
    }
    let content = result["data"]["content"]
        .as_str()
        .ok_or_else(|| format!("tool result has no content: {result}"))?;
    Ok(Some(content.to_string()))
}

fn function_call(call_id: &str, name: &str, arguments: Value) -> Value {
    json!({
        "type": "function_call",
        "id": format!("fc_{call_id}"),
        "call_id": call_id,
        "name": name,
        "arguments": arguments.to_string(),
    })
}

fn message(text: &str) -> Value {
    json!({
        "type": "message",
        "id": "msg_fixture",
        "role": "assistant",
        "status": "completed",
        "content": [{ "type": "output_text", "text": text, "annotations": [] }],
    })
}

fn saw_tool_content(requests: &[Value], prompt: &str, content: &str) -> bool {
    requests.iter().any(|request| {
        request.to_string().contains(prompt)
            && request["input"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["type"] == "function_call_output"
                        && item["output"]
                            .as_str()
                            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                            .and_then(|result| {
                                result["data"]["content"].as_str().map(str::to_string)
                            })
                            .is_some_and(|value| value == content)
                })
            })
    })
}

#[tokio::test]
async fn supervisor_isolates_workspace_workers_and_restores_stopped_sessions() {
    let sandbox = Sandbox::new();
    let server = ModelServer::start().await;
    sandbox.configure(server.address);
    let supervisor = Supervisor::start(&sandbox).await;
    let selected = sandbox.cwd.join("project #1");
    std::fs::create_dir_all(&selected).unwrap();
    std::fs::write(sandbox.cwd.join("file.txt"), "not a directory").unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(IO_TIMEOUT)
        .build()
        .unwrap();
    let browse_url = format!("http://{}/v1/workspaces/directories", supervisor.address);
    assert_eq!(client.get(&browse_url).send().await.unwrap().status(), 401);
    let listing: Value = client
        .get(&browse_url)
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        listing["path"],
        json!(dunce::canonicalize(&sandbox.cwd).unwrap())
    );
    assert_eq!(
        listing["directories"],
        json!([{
            "name": "project #1", "path": dunce::canonicalize(&selected).unwrap()
        }])
    );
    let mut selected_url = reqwest::Url::parse(&browse_url).unwrap();
    selected_url
        .query_pairs_mut()
        .append_pair("path", selected.to_str().unwrap());
    let nested: Value = client
        .get(selected_url)
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(nested["path"], listing["directories"][0]["path"]);
    assert_eq!(nested["parent"], listing["path"]);
    assert_eq!(nested["directories"], json!([]));
    for path in [sandbox.cwd.join("missing"), sandbox.cwd.join("file.txt")] {
        let mut url = reqwest::Url::parse(&browse_url).unwrap();
        url.query_pairs_mut()
            .append_pair("path", path.to_str().unwrap());
        let response = client.get(url).bearer_auth(TOKEN).send().await.unwrap();
        assert_eq!(response.status(), 400);
    }
    let (status, body) = http(supervisor.address, "GET", "/v1/workspaces", None).await;
    expect_status(status, 200, "workspace registry after browsing", &body);
    assert_eq!(
        json_body(&body, "workspaces")["workspaces"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let (status, body) = http(supervisor.address, "GET", "/v1/state", None).await;
    expect_status(status, 200, "default workspace compatibility", &body);
    assert_eq!(
        json_body(&body, "default state")["workspace_dir"],
        json!(dunce::canonicalize(&sandbox.cwd).unwrap())
    );
    let default = json_body(&body, "default state");
    let session = default["session"]["id"].as_str().unwrap();
    let instance = default["instance_id"].as_str().unwrap();
    let (status, body) = http(
        supervisor.address,
        "PATCH",
        &format!("/v1/settings?session_id={session}&instance_id={instance}"),
        Some(&json!({"permission_mode": "yolo", "redact_enabled": false})),
    )
    .await;
    expect_status(status, 202, "default and global settings", &body);

    let initial = json!({
        "model_id": "secondary/session-model",
        "permission_mode": "safe",
        "reasoning_effort": "deep",
        "fast_mode": "fast",
        "fake_client": "codex",
    });
    let config_before = std::fs::read(&sandbox.config).unwrap();
    for (field, value) in [
        ("model_id", "missing/model"),
        ("reasoning_effort", "medium"),
    ] {
        let mut invalid = initial.clone();
        invalid[field] = json!(value);
        let (status, body) = http(supervisor.address, "POST", "/v1/sessions", Some(&invalid)).await;
        expect_status(status, 400, "invalid initial settings", &body);
        assert!(
            json_body(&body, "initial settings error")["error"]["message"]
                .as_str()
                .unwrap()
                .contains(field)
        );
    }
    let (status, body) = http(supervisor.address, "GET", "/v1/state", None).await;
    expect_status(
        status,
        200,
        "default session after rejected creation",
        &body,
    );
    assert_eq!(
        json_body(&body, "unchanged default session")["instance_id"],
        instance
    );
    let (status, body) = http(supervisor.address, "POST", "/v1/sessions", Some(&initial)).await;
    expect_status(status, 201, "create with initial settings", &body);
    let created = json_body(&body, "new session");
    let settings = &created["snapshot"]["settings"];
    for (field, value) in initial.as_object().unwrap() {
        assert_eq!(&settings[field], value, "{field}");
    }
    assert_eq!(settings["model_label"], "session-model");
    assert_eq!(std::fs::read(&sandbox.config).unwrap(), config_before);
    let id = created["session_id"].as_str().unwrap();
    let records: Vec<Value> = std::fs::read_to_string(sandbox.sessions.join(format!("{id}.jsonl")))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records[0]["kind"], "session_started");
    assert_eq!(records[0]["model"], initial["model_id"]);
    assert!(
        records
            .iter()
            .any(|record| record["kind"] == "reasoning_effort_changed"
                && record["model_id"] == initial["model_id"]
                && record["effort"] == "deep")
    );
    assert!(
        records
            .iter()
            .any(|record| record["kind"] == "fast_mode_changed"
                && record["model_id"] == initial["model_id"]
                && record["tier"] == initial["fast_mode"])
    );
    assert!(
        records.iter().any(
            |record| record["kind"] == "fake_client_changed" && record["new_client"] == "codex"
        )
    );
    assert!(
        records
            .iter()
            .any(|record| record["kind"] == "permission_mode_changed"
                && record["new_mode"] == "safe")
    );

    let alpha = open_workspace(&supervisor, &sandbox.alpha).await;
    let beta = open_workspace(&supervisor, &sandbox.beta).await;

    for (id, dir, width) in [(&alpha, &sandbox.alpha, 1), (&beta, &sandbox.beta, 2)] {
        let path = dir.join("preview 1.png");
        image::RgbaImage::new(width, 1).save(&path).unwrap();
        let response = client
            .get(format!(
                "http://{}/w/{id}/v1/workspace-image?path=preview%201.png",
                supervisor.address
            ))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.bytes().await.unwrap(),
            std::fs::read(path).unwrap()
        );
    }

    let alpha_state = workspace_state(&supervisor, &alpha).await;
    let beta_state = workspace_state(&supervisor, &beta).await;
    assert_eq!(
        alpha_state["workspace_dir"],
        json!(dunce::canonicalize(&sandbox.alpha).unwrap())
    );
    assert_eq!(
        beta_state["workspace_dir"],
        json!(dunce::canonicalize(&sandbox.beta).unwrap())
    );
    let alpha_session = alpha_state["session"]["id"].as_str().unwrap().to_string();
    let beta_session = beta_state["session"]["id"].as_str().unwrap().to_string();

    let alpha_instance = alpha_state["instance_id"].as_str().unwrap();
    let beta_instance = beta_state["instance_id"].as_str().unwrap();
    assert_sse_connected(&supervisor, &alpha, &alpha_session, alpha_instance).await;
    let (status, body) = http(
        supervisor.address,
        "PATCH",
        &format!("/w/{alpha}/v1/settings?session_id={alpha_session}&instance_id={alpha_instance}"),
        Some(&json!({"permission_mode": "yolo", "toggle_mcp_server": "docs"})),
    )
    .await;
    expect_status(status, 202, "scoped session settings", &body);

    submit_prompt(
        &supervisor,
        &alpha,
        &alpha_session,
        alpha_instance,
        "alpha-turn-1",
        ALPHA_PROMPT,
    )
    .await;
    submit_prompt(
        &supervisor,
        &beta,
        &beta_session,
        beta_instance,
        "beta-turn-1",
        BETA_PROMPT,
    )
    .await;
    wait_for_message(&supervisor, &alpha, &alpha_session, ALPHA_CONTENT).await;
    wait_for_message(&supervisor, &beta, &beta_session, BETA_CONTENT).await;
    let alpha_settings = workspace_state(&supervisor, &alpha).await;
    let beta_settings = workspace_state(&supervisor, &beta).await;
    assert_eq!(
        alpha_settings["settings"]["mcp_servers"][0]["enabled"],
        true
    );
    assert_eq!(
        beta_settings["settings"]["mcp_servers"][0]["enabled"],
        false
    );

    let requests = server.requests();
    assert!(
        saw_tool_content(&requests, ALPHA_PROMPT, ALPHA_CONTENT),
        "alpha worker did not read its own fixture"
    );
    assert!(
        saw_tool_content(&requests, BETA_PROMPT, BETA_CONTENT),
        "beta worker did not read its own fixture"
    );

    let path = format!("/w/{beta}/v1/sessions/{alpha_session}/resume");
    let (status, body) = http(supervisor.address, "POST", &path, None).await;
    expect_status(
        status,
        404,
        "cross-workspace session resume must not find the session",
        &body,
    );

    let path = format!("/v1/workspaces/{alpha}");
    let (status, body) = http(supervisor.address, "DELETE", &path, None).await;
    expect_status(
        status,
        409,
        "running workspace must be stopped before removal",
        &body,
    );

    let old_approval = request_write(&supervisor, &alpha, &alpha_session, alpha_instance).await;
    let (status, body) = http(
        supervisor.address,
        "POST",
        &format!("/w/{alpha}/v1/interrupt?session_id={alpha_session}&instance_id={alpha_instance}"),
        None,
    )
    .await;
    expect_status(status, 202, "interrupt pending write", &body);
    timeout(TURN_TIMEOUT, async {
        loop {
            let state = workspace_state(&supervisor, &alpha).await;
            if state["session"]["status"] == "idle" && state["pending_permissions"] == json!([]) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("pending write cancelled");
    assert!(!sandbox.alpha.join(WRITE_PATH).exists());

    let path = format!("/v1/workspaces/{alpha}/stop");
    let (status, body) = http(supervisor.address, "POST", &path, None).await;
    expect_status(status, 204, "stop alpha workspace", &body);

    let path = format!("/w/{alpha}/v1/state");
    let (status, body) = http(supervisor.address, "GET", &path, None).await;
    expect_status(status, 409, "stopped workspace proxy", &body);

    let beta_state = workspace_state(&supervisor, &beta).await;
    assert_eq!(beta_state["session"]["id"].as_str().unwrap(), beta_session);
    submit_prompt(
        &supervisor,
        &beta,
        &beta_session,
        beta_instance,
        "beta-turn-2",
        BETA_SECOND_PROMPT,
    )
    .await;
    wait_for_message(&supervisor, &beta, &beta_session, BETA_SECOND_CONTENT).await;

    let beta_url = format!("/w/{beta}/v1/sessions/{beta_session}");
    let (status, body) = http(
        supervisor.address,
        "POST",
        &format!("{beta_url}/close?instance_id={beta_instance}"),
        None,
    )
    .await;
    expect_status(status, 204, "close beta session", &body);
    let (status, body) = http(
        supervisor.address,
        "GET",
        &format!("/w/{beta}/v1/state"),
        None,
    )
    .await;
    expect_status(status, 404, "beta worker has no active session", &body);
    let reopened = timeout(IO_TIMEOUT, async {
        loop {
            let (status, body) = http(
                supervisor.address,
                "POST",
                &format!("{beta_url}/resume"),
                None,
            )
            .await;
            if status == 409 {
                tokio::time::sleep(Duration::from_millis(25)).await;
                continue;
            }
            expect_status(status, 200, "resume beta in the same worker", &body);
            break json_body(&body, "reopened beta");
        }
    })
    .await
    .expect("beta transcript writer should be released");
    assert_eq!(reopened["session_id"], beta_session);
    let reopened_instance = reopened["instance_id"].as_str().unwrap();
    assert_ne!(reopened_instance, beta_instance);
    wait_for_message(&supervisor, &beta, &beta_session, BETA_SECOND_CONTENT).await;
    let (status, body) = http(
        supervisor.address,
        "POST",
        &format!("{beta_url}/close?instance_id={reopened_instance}"),
        None,
    )
    .await;
    expect_status(status, 204, "close reopened beta", &body);
    let (status, body) = http(supervisor.address, "DELETE", &beta_url, None).await;
    expect_status(status, 204, "delete beta after close", &body);
    assert!(
        !sandbox
            .sessions
            .join(format!("{beta_session}.jsonl"))
            .exists()
    );

    let path = format!("/v1/workspaces/{alpha}/start");
    let (status, body) = http(supervisor.address, "POST", &path, None).await;
    expect_status(status, 200, "restart alpha workspace", &body);

    let path = format!("/w/{alpha}/v1/sessions/{alpha_session}/resume");
    let (status, body) = http(supervisor.address, "POST", &path, None).await;
    expect_status(status, 200, "resume alpha session after restart", &body);
    let resumed = json_body(&body, "resume alpha session");
    assert_eq!(resumed["session_id"].as_str().unwrap(), alpha_session);
    assert_ne!(resumed["instance_id"].as_str().unwrap(), alpha_instance);
    assert_eq!(resumed["instance_id"], resumed["snapshot"]["instance_id"]);
    let stale =
        format!("/w/{alpha}/v1/interrupt?session_id={alpha_session}&instance_id={alpha_instance}");
    let (status, body) = http(supervisor.address, "POST", &stale, None).await;
    expect_status(status, 409, "interrupt for the old instance", &body);
    assert_eq!(
        json_body(&body, "stale interrupt")["error"]["code"],
        "instance_changed"
    );

    let alpha_state = workspace_state(&supervisor, &alpha).await;
    assert_eq!(
        alpha_state["session"]["id"].as_str().unwrap(),
        alpha_session
    );
    wait_for_message(&supervisor, &alpha, &alpha_session, ALPHA_CONTENT).await;

    let instance = resumed["instance_id"].as_str().unwrap();
    let approval = request_write(&supervisor, &alpha, &alpha_session, instance).await;
    assert_ne!(old_approval, approval);
    for (request, expected) in [(&old_approval, 409), (&approval, 200)] {
        let pending = workspace_state(&supervisor, &alpha).await;
        assert_eq!(pending["pending_permissions"][0]["request_id"], approval);
        assert!(!sandbox.alpha.join(WRITE_PATH).exists());
        let (status, body) = http(
            supervisor.address,
            "POST",
            &format!("/w/{alpha}/v1/permissions/{request}"),
            Some(&json!({"decision": "allow_once"})),
        )
        .await;
        expect_status(status, expected, request, &body);
    }
    wait_for_message(&supervisor, &alpha, &alpha_session, WRITE_PATH).await;
    assert_eq!(
        std::fs::read_to_string(sandbox.alpha.join(WRITE_PATH)).unwrap(),
        "approved"
    );

    let (status, body) = http(
        supervisor.address,
        "POST",
        &format!("/v1/workspaces/{alpha}/stop"),
        None,
    )
    .await;
    expect_status(status, 204, "stop before removal", &body);
    let (status, body) = http(
        supervisor.address,
        "DELETE",
        &format!("/v1/workspaces/{alpha}"),
        None,
    )
    .await;
    expect_status(status, 204, "remove stopped workspace", &body);
    let config = std::fs::read(&sandbox.config).unwrap();
    let (status, body) = http(
        supervisor.address,
        "PATCH",
        &format!("/w/{alpha}/v1/settings"),
        Some(&json!({"redact_enabled": true})),
    )
    .await;
    expect_status(status, 409, "settings for removed workspace", &body);
    assert_eq!(std::fs::read(&sandbox.config).unwrap(), config);
    assert_eq!(
        std::fs::read_to_string(sandbox.alpha.join(READ_PATH)).unwrap(),
        ALPHA_CONTENT
    );
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(sandbox.config.parent().unwrap().join("web_workspaces.json"))
            .unwrap(),
    )
    .unwrap();
    assert!(
        manifest["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .all(|view| view["id"] != alpha)
    );
    assert_eq!(open_workspace(&supervisor, &sandbox.alpha).await, alpha);
    let (status, body) = http(
        supervisor.address,
        "POST",
        &format!("/w/{alpha}/v1/sessions/{alpha_session}/resume"),
        None,
    )
    .await;
    expect_status(status, 200, "history survives workspace removal", &body);

    server.assert_clean();
    supervisor.terminate().await;
}

#[tokio::test]
async fn chatgpt_callback_is_protected_and_scoped_to_the_pending_sign_in() {
    let sandbox = Sandbox::new();
    let server = Supervisor::start(&sandbox).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{}/v1/config/chatgpt", server.address);
    let start = || client.post(format!("{base}/login")).json(&json!({}));
    assert_eq!(start().send().await.unwrap().status(), 401);
    let pending = start()
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let ticket = pending["ticket"].as_str().unwrap();
    let url = reqwest::Url::parse(pending["url"].as_str().unwrap()).unwrap();
    let query = url
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    let callback = format!(
        "{}?state={}&error=access_denied",
        query["redirect_uri"], query["state"]
    );
    let poll = |body: Value| {
        client
            .post(format!("{base}/poll"))
            .bearer_auth(TOKEN)
            .json(&body)
    };
    let invalid =
        poll(json!({"ticket":ticket,"callback":"http://127.0.0.1:1234/auth/callback?code=wrong"}))
            .send()
            .await
            .unwrap();
    assert_eq!(invalid.status(), 400);
    let mut reply = poll(json!({"ticket":ticket,"callback":callback}))
        .send()
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
    while reply.status().is_success() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "login did not finish"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
        reply = poll(json!({"ticket":ticket})).send().await.unwrap();
    }
    assert_eq!(
        reply.json::<Value>().await.unwrap()["error"]["message"],
        "chatgpt.denied"
    );
    assert!(!sandbox.config.exists());
    server.terminate().await;
}
