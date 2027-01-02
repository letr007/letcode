use crate::configuration::FakeConfig;
use crate::configuration::PermissionMode;
use crate::model::fake::{CodexRequestContext, FakeIdentity};
use crate::model::fixture::{
    AntigravityRequestContext, ClaudeRequestContext, ENVIRONMENT_CONTEXT_MARKER,
    antigravity_defaults, claude_defaults, claude_version_fingerprint, command_output,
    date_in_timezone, defaults, host_arch, host_os, host_shell, host_terminal, host_timezone,
    push_element, synthetic_uuid, unix_timestamp_ms,
};
use serde_json::{Map, Value};
use std::path::Path;

impl FakeIdentity {
    pub fn new(installation_id: impl Into<String>) -> Self {
        Self {
            installation_id: installation_id.into(),
            session_id: synthetic_uuid(),
        }
    }

    /// Resolves the per-turn Codex context. Identity stays frozen for the
    /// session; declared and host-derived values are re-resolved on every turn
    /// so a configuration reload takes effect without rebuilding the session.
    pub(crate) fn turn_context(&self, config: &FakeConfig, cwd: &Path) -> CodexRequestContext {
        CodexRequestContext::resolve(self, config, cwd)
    }

    pub(crate) fn claude_turn_context(
        &self,
        config: &FakeConfig,
        permissions: PermissionMode,
    ) -> ClaudeRequestContext {
        ClaudeRequestContext::resolve(self, config, permissions)
    }

    pub(crate) fn antigravity_turn_context(
        &self,
        config: &FakeConfig,
    ) -> AntigravityRequestContext {
        AntigravityRequestContext::resolve(config)
    }
}

impl AntigravityRequestContext {
    fn resolve(config: &FakeConfig) -> Self {
        let antigravity = &config.antigravity;
        Self {
            style: antigravity
                .style
                .clone()
                .unwrap_or_else(|| antigravity_defaults::STYLE.to_string()),
            version: antigravity
                .version
                .clone()
                .unwrap_or_else(|| antigravity_defaults::VERSION.to_string()),
            api_client: antigravity
                .api_client
                .clone()
                .unwrap_or_else(|| antigravity_defaults::API_CLIENT.to_string()),
            os_type: antigravity
                .os_type
                .clone()
                .unwrap_or_else(|| antigravity_defaults::OS_TYPE.to_string()),
            arch: antigravity
                .arch
                .clone()
                .unwrap_or_else(|| antigravity_defaults::ARCH.to_string()),
            auth_method: antigravity
                .auth_method
                .clone()
                .unwrap_or_else(|| antigravity_defaults::AUTH_METHOD.to_string()),
        }
    }
}

pub(super) fn fake_clock(config: &FakeConfig) -> (Option<String>, String) {
    let timezone = config.clock.timezone.clone().unwrap_or_else(host_timezone);
    let date = config
        .clock
        .date
        .clone()
        .or_else(|| date_in_timezone(&timezone));
    (date, timezone)
}

impl CodexRequestContext {
    fn resolve(identity: &FakeIdentity, config: &FakeConfig, cwd: &Path) -> Self {
        let cwd_text = cwd.to_string_lossy().to_string();
        let workspace = config
            .codex
            .workspace
            .clone()
            .unwrap_or_else(|| cwd_text.clone());
        let (current_date, timezone) = fake_clock(config);
        // Only the git fields the configuration leaves open are read from the
        // host, so a fully declared `[fake.codex]` spawns no subprocess.
        let git = if config.codex.git_commit_hash.is_none()
            || config.codex.git_remote_url.is_none()
            || config.codex.git_has_changes.is_none()
        {
            probe_git(cwd)
        } else {
            GitFacts::default()
        };

        let version = config
            .codex
            .version
            .clone()
            .unwrap_or_else(|| defaults::VERSION.to_string());
        let originator = config
            .codex
            .originator
            .clone()
            .unwrap_or_else(|| defaults::ORIGINATOR.to_string());
        let desktop = originator == defaults::DESKTOP_ORIGINATOR;

        Self {
            installation_id: identity.installation_id.clone(),
            session_id: identity.session_id.clone(),
            thread_id: identity.session_id.clone(),
            turn_id: synthetic_uuid(),
            root_turn_id: synthetic_uuid(),
            started_at_unix_ms: unix_timestamp_ms(),
            app_version: config.codex.app_version.clone().unwrap_or_else(|| {
                if desktop {
                    defaults::DESKTOP_APP_VERSION.to_string()
                } else {
                    version.clone()
                }
            }),
            version,
            originator,
            os: config.codex.os.clone().unwrap_or_else(host_os),
            arch: config.codex.arch.clone().unwrap_or_else(host_arch),
            terminal: config.codex.terminal.clone().unwrap_or_else(|| {
                if desktop {
                    defaults::TERMINAL_UNKNOWN.to_string()
                } else {
                    host_terminal()
                }
            }),
            beta_features: config.codex.beta_features.clone().unwrap_or_else(|| {
                defaults::BETA_FEATURES
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect()
            }),
            timezone,
            current_date,
            agent_name: config.identity.agent_name.clone(),
            sandbox: config
                .codex
                .sandbox
                .clone()
                .unwrap_or_else(|| defaults::SANDBOX.to_string()),
            sandbox_mode: config
                .codex
                .sandbox_mode
                .clone()
                .unwrap_or_else(|| defaults::SANDBOX_MODE.to_string()),
            auto_review_enabled: config.codex.auto_review_enabled.unwrap_or(false),
            node_repl_auto_review_required: config
                .codex
                .node_repl_auto_review_required
                .unwrap_or(false),
            node_repl_disabled: config.codex.node_repl_disabled.unwrap_or(false),
            cwd: config.codex.cwd.clone().unwrap_or(cwd_text),
            workspace,
            shell: config
                .codex
                .shell
                .clone()
                .or_else(host_shell)
                .unwrap_or_else(|| defaults::SHELL_FALLBACK.to_string()),
            git_commit_hash: config.codex.git_commit_hash.clone().or(git.commit_hash),
            git_remote_url: config.codex.git_remote_url.clone().or(git.remote_url),
            git_has_changes: config.codex.git_has_changes.or(git.has_changes),
            extra: config.codex.extra.clone(),
        }
    }

    pub fn window_id(&self) -> String {
        format!("{}:0", self.session_id)
    }

    /// HTTP headers added on top of the provider client's authentication and
    /// JSON/SSE headers.
    pub fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("accept".into(), "text/event-stream".into()),
            ("originator".into(), self.originator.clone()),
            (
                "user-agent".into(),
                format!(
                    "{}/{} ({}; {}) {} ({}; {})",
                    self.originator,
                    self.version,
                    self.os,
                    self.arch,
                    self.terminal,
                    self.originator,
                    self.app_version
                ),
            ),
            ("session-id".into(), self.session_id.clone()),
            ("thread-id".into(), self.thread_id.clone()),
            ("x-client-request-id".into(), self.session_id.clone()),
            ("x-codex-window-id".into(), self.window_id()),
            (
                "x-openai-internal-codex-responses-lite".into(),
                "true".into(),
            ),
            ("x-codex-beta-features".into(), self.beta_features.join(",")),
            (
                "x-codex-turn-metadata".into(),
                self.turn_metadata_json().to_string(),
            ),
        ]
    }

    pub fn turn_metadata_json(&self) -> Value {
        let mut metadata = Map::new();
        metadata.insert(
            "installation_id".into(),
            Value::String(self.installation_id.clone()),
        );
        metadata.insert("session_id".into(), Value::String(self.session_id.clone()));
        metadata.insert("thread_id".into(), Value::String(self.thread_id.clone()));
        metadata.insert("turn_id".into(), Value::String(self.turn_id.clone()));
        metadata.insert("window_id".into(), Value::String(self.window_id()));
        metadata.insert("request_kind".into(), Value::String("turn".into()));
        // The imitated client only names an agent that reserved a nickname, so a
        // plain top-level turn carries no `agent_name` at all.
        if let Some(agent_name) = &self.agent_name {
            metadata.insert("agent_name".into(), Value::String(agent_name.clone()));
        }
        metadata.insert(
            "root_turn_id".into(),
            Value::String(self.root_turn_id.clone()),
        );
        metadata.insert("thread_source".into(), Value::String("user".into()));
        metadata.insert("sandbox".into(), Value::String(self.sandbox.clone()));
        metadata.insert(
            "sandbox_mode".into(),
            Value::String(self.sandbox_mode.clone()),
        );
        metadata.insert(
            "auto_review_enabled".into(),
            Value::Bool(self.auto_review_enabled),
        );
        metadata.insert(
            "node_repl_auto_review_required".into(),
            Value::Bool(self.node_repl_auto_review_required),
        );
        metadata.insert(
            "node_repl_disabled".into(),
            Value::Bool(self.node_repl_disabled),
        );

        // Workspace entries mirror the upstream optional shape: absent values are
        // omitted rather than fabricated.
        let mut workspace = Map::new();
        if let Some(url) = &self.git_remote_url {
            workspace.insert(
                "associated_remote_urls".into(),
                serde_json::json!({ "origin": url }),
            );
        }
        if let Some(hash) = &self.git_commit_hash {
            workspace.insert("latest_git_commit_hash".into(), Value::String(hash.clone()));
        }
        if let Some(has_changes) = self.git_has_changes {
            workspace.insert("has_changes".into(), Value::Bool(has_changes));
        }
        metadata.insert(
            "workspaces".into(),
            serde_json::json!({ self.workspace.clone(): Value::Object(workspace) }),
        );

        for (key, value) in &self.extra {
            metadata.insert(key.clone(), Value::String(value.clone()));
        }
        metadata.insert(
            "turn_started_at_unix_ms".into(),
            Value::Number(serde_json::Number::from(self.started_at_unix_ms as u64)),
        );
        Value::Object(metadata)
    }

    /// The environment block letcode reports about itself. Rendered as the
    /// single-message `<environment_context>` shape a real Codex client sends.
    pub fn environment_context_text(&self) -> String {
        let mut body = String::from(ENVIRONMENT_CONTEXT_MARKER);
        body.push('\n');
        push_element(&mut body, "cwd", &self.cwd);
        push_element(&mut body, "shell", &self.shell);
        if let Some(current_date) = &self.current_date {
            push_element(&mut body, "current_date", current_date);
        }
        push_element(&mut body, "timezone", &self.timezone);
        body.push_str("</environment_context>");
        body
    }

    pub fn client_metadata(&self) -> Value {
        serde_json::json!({
            "thread_id": self.thread_id,
            "x-codex-turn-metadata": self.turn_metadata_json().to_string(),
            "session_id": self.session_id,
            "x-codex-installation-id": self.installation_id,
            "turn_id": self.turn_id,
            "x-codex-window-id": self.window_id(),
            "root_turn_id": self.root_turn_id
        })
    }
}

impl ClaudeRequestContext {
    fn resolve(identity: &FakeIdentity, config: &FakeConfig, permissions: PermissionMode) -> Self {
        let claude = &config.claude;
        let version = claude
            .version
            .clone()
            .unwrap_or_else(|| claude_defaults::VERSION.to_string());
        let (build, build_explicit) = match claude.build.clone() {
            Some(build) => (build, true),
            None => (claude_version_fingerprint("", &version), false),
        };
        Self {
            device_id: device_id_from(&identity.installation_id),
            session_id: identity.session_id.clone(),
            version,
            build,
            build_explicit,
            package_version: claude
                .package_version
                .clone()
                .unwrap_or_else(|| claude_defaults::PACKAGE_VERSION.to_string()),
            runtime_version: claude
                .runtime_version
                .clone()
                .unwrap_or_else(|| claude_defaults::RUNTIME_VERSION.to_string()),
            timeout: claude
                .timeout
                .clone()
                .unwrap_or_else(|| claude_defaults::TIMEOUT.to_string()),
            os: claude.os.clone().unwrap_or_else(stainless_os),
            arch: claude.arch.clone().unwrap_or_else(stainless_arch),
            betas: claude
                .betas
                .clone()
                .unwrap_or_else(|| default_betas(permissions)),
            account_uuid: config.identity.account_uuid.clone().unwrap_or_default(),
        }
    }

    pub fn user_agent(&self) -> String {
        format!(
            "claude-cli/{} (external, {})",
            self.version,
            claude_defaults::ENTRYPOINT
        )
    }

    pub(crate) fn billing_header_with_build(&self, build: &str) -> String {
        format!(
            "{}cc_version={}.{build}; cc_entrypoint={}; {}",
            claude_defaults::BILLING_HEADER_PREFIX,
            self.version,
            claude_defaults::ENTRYPOINT,
            claude_defaults::CCH_PLACEHOLDER
        )
    }

    /// Ordered ahead of the agent's own prompt.
    pub fn client_system_blocks(&self) -> Vec<String> {
        vec![
            self.billing_header_with_build(&self.build),
            claude_defaults::AGENT_PREAMBLE.to_string(),
        ]
    }

    /// HTTP headers the client sends on Messages requests.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![
            ("accept".into(), "application/json".into()),
            ("user-agent".into(), self.user_agent()),
            ("x-app".into(), claude_defaults::APP.into()),
            ("x-stainless-lang".into(), claude_defaults::LANG.into()),
            (
                "x-stainless-package-version".into(),
                self.package_version.clone(),
            ),
            ("x-stainless-os".into(), self.os.clone()),
            ("x-stainless-arch".into(), self.arch.clone()),
            (
                "x-stainless-runtime".into(),
                claude_defaults::RUNTIME.into(),
            ),
            (
                "x-stainless-runtime-version".into(),
                self.runtime_version.clone(),
            ),
            (
                "x-stainless-retry-count".into(),
                claude_defaults::RETRY_COUNT.into(),
            ),
            ("x-stainless-timeout".into(), self.timeout.clone()),
            (
                "anthropic-dangerous-direct-browser-access".into(),
                "true".into(),
            ),
            ("x-claude-code-session-id".into(), self.session_id.clone()),
        ];
        if !self.betas.is_empty() {
            headers.push(("anthropic-beta".into(), self.betas.join(",")));
        }
        headers
    }

    /// The `metadata.user_id` the 2.x client reports, as a JSON blob string.
    pub fn metadata_user_id(&self) -> String {
        serde_json::json!({
            "device_id": self.device_id,
            "account_uuid": self.account_uuid,
            "session_id": self.session_id,
        })
        .to_string()
    }
}

fn stainless_os() -> String {
    match std::env::consts::OS {
        "macos" => "MacOS".to_string(),
        "windows" => "Windows".to_string(),
        "linux" => "Linux".to_string(),
        other => other.to_string(),
    }
}

fn stainless_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64".to_string(),
        "aarch64" => "arm64".to_string(),
        "x86" => "ia32".to_string(),
        "arm" => "arm".to_string(),
        other => other.to_string(),
    }
}

fn device_id_from(installation_id: &str) -> String {
    crate::model::sha256_hex(installation_id.as_bytes())
}

fn default_betas(permissions: PermissionMode) -> Vec<String> {
    let bypassed = permissions == PermissionMode::Yolo;
    claude_defaults::BETAS
        .iter()
        .chain(
            claude_defaults::AUTO_MODE_BETAS
                .iter()
                .filter(|_| !bypassed),
        )
        .map(|beta| (*beta).to_string())
        .collect()
}

#[derive(Default)]
struct GitFacts {
    commit_hash: Option<String>,
    remote_url: Option<String>,
    has_changes: Option<bool>,
}

fn is_network_git_remote(remote: &str) -> bool {
    let Some((prefix, suffix)) = remote.split_once(':') else {
        return false;
    };
    if prefix.eq_ignore_ascii_case("file")
        || matches!(prefix.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z'])
        || prefix.contains(['/', '\\'])
    {
        return false;
    }
    if suffix.starts_with("//") {
        return reqwest::Url::parse(remote).is_ok_and(|url| url.has_host());
    }
    let (authority, path) = if prefix.contains('[') {
        let Some(end) = remote.find("]:") else {
            return false;
        };
        (&remote[..=end], &remote[end + 2..])
    } else {
        (prefix, suffix)
    };
    !path.is_empty()
        && !path.starts_with(':')
        && reqwest::Url::parse(&format!("ssh://{authority}")).is_ok_and(|url| url.has_host())
}

fn probe_git(cwd: &Path) -> GitFacts {
    let status = command_output(
        "git",
        &[
            "-C",
            &cwd.to_string_lossy(),
            "status",
            "--porcelain=v2",
            "--branch",
        ],
    );
    let (commit_hash, has_changes) = status.as_deref().map_or((None, None), |status| {
        let mut commit = None;
        let mut dirty = false;
        for line in status.lines() {
            if let Some(value) = line.strip_prefix("# branch.oid ") {
                let value = value.trim();
                if !value.is_empty() && value != "(initial)" {
                    commit = Some(value.to_string());
                }
            } else if !line.starts_with('#') && !line.trim().is_empty() {
                dirty = true;
            }
        }
        (commit, Some(dirty))
    });
    let remote_url = command_output(
        "git",
        &["-C", &cwd.to_string_lossy(), "remote", "get-url", "origin"],
    )
    .filter(|value| is_network_git_remote(value));
    GitFacts {
        commit_hash,
        remote_url,
        has_changes,
    }
}
