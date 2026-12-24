use super::value::required_non_empty;
use anyhow::{Result, bail};
use indexmap::IndexMap;
use serde::Deserialize;

/// Mirrors the Codex turn-metadata extension limits so declared extra keys
/// cannot exceed what a real client would send.
const MAX_FAKE_EXTRA_ENTRIES: usize = 16;
const MAX_FAKE_EXTRA_KEY_BYTES: usize = 64;
const MAX_FAKE_EXTRA_VALUE_BYTES: usize = 128;
/// Keys the Codex turn metadata owns. A declared `[fake.codex.extra]` entry may
/// not shadow them, mirroring the reserved-key rule the upstream metadata shape
/// applies.
const RESERVED_FAKE_EXTRA_KEYS: &[&str] = &[
    "installation_id",
    "x-codex-installation-id",
    "session_id",
    "thread_id",
    "agent_name",
    "turn_id",
    "window_id",
    "x-codex-window-id",
    "x-codex-turn-metadata",
    "x-codex-parent-thread-id",
    "x-openai-subagent",
    "request_kind",
    "root_turn_id",
    "parent_turn_id",
    "parent_thread_id",
    "forked_from_thread_id",
    "subagent_kind",
    "thread_source",
    "sandbox",
    "sandbox_mode",
    "auto_review_enabled",
    "node_repl_auto_review_required",
    "node_repl_disabled",
    "workspaces",
    "turn_started_at_unix_ms",
    "tool_namespaces_info",
    "code_mode_tool_names",
    "compaction",
];

/// Declarative values used when the session-level `/fake` switch is on.
///
/// Every field is optional. Absent values resolve in [`crate::fake`] rather
/// than here: outward-facing attributes (OS, architecture, terminal, working
/// directory) come from the real host, identity values are generated, and
/// attributes letcode has no equivalent for fall back to the imitated client's
/// typical values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeConfig {
    pub identity: FakeIdentityConfig,
    pub clock: FakeClockConfig,
    pub codex: FakeCodexConfig,
    pub claude: FakeClaudeConfig,
    pub antigravity: FakeAntigravityConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeIdentityConfig {
    pub installation_id: Option<String>,
    pub agent_name: Option<String>,
    /// Account id the Claude profile reports; derived when absent.
    pub account_uuid: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeClockConfig {
    /// IANA zone name (for example `Asia/Shanghai`). When absent the real
    /// host zone is used.
    pub timezone: Option<String>,
    /// Explicit `YYYY-MM-DD` override. When absent the date is derived from
    /// the real clock in the declared zone.
    pub date: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeCodexConfig {
    pub version: Option<String>,
    pub app_version: Option<String>,
    pub originator: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub terminal: Option<String>,
    pub beta_features: Option<Vec<String>>,
    pub sandbox: Option<String>,
    pub sandbox_mode: Option<String>,
    pub auto_review_enabled: Option<bool>,
    pub node_repl_auto_review_required: Option<bool>,
    pub node_repl_disabled: Option<bool>,
    pub cwd: Option<String>,
    pub workspace: Option<String>,
    pub shell: Option<String>,
    pub git_commit_hash: Option<String>,
    pub git_remote_url: Option<String>,
    pub git_has_changes: Option<bool>,
    pub extra: IndexMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeClaudeConfig {
    pub version: Option<String>,
    pub build: Option<String>,
    pub package_version: Option<String>,
    pub runtime_version: Option<String>,
    pub timeout: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub betas: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeAntigravityConfig {
    pub style: Option<String>,
    pub version: Option<String>,
    pub api_client: Option<String>,
    pub os_type: Option<String>,
    pub arch: Option<String>,
    pub auth_method: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawFakeConfig {
    identity: Option<RawFakeIdentityConfig>,
    clock: Option<RawFakeClockConfig>,
    codex: Option<RawFakeCodexConfig>,
    claude: Option<RawFakeClaudeConfig>,
    antigravity: Option<RawFakeAntigravityConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFakeIdentityConfig {
    installation_id: Option<String>,
    agent_name: Option<String>,
    account_uuid: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFakeClockConfig {
    timezone: Option<String>,
    date: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFakeCodexConfig {
    version: Option<String>,
    app_version: Option<String>,
    originator: Option<String>,
    os: Option<String>,
    arch: Option<String>,
    terminal: Option<String>,
    beta_features: Option<Vec<String>>,
    sandbox: Option<String>,
    sandbox_mode: Option<String>,
    auto_review_enabled: Option<bool>,
    node_repl_auto_review_required: Option<bool>,
    node_repl_disabled: Option<bool>,
    cwd: Option<String>,
    workspace: Option<String>,
    shell: Option<String>,
    git_commit_hash: Option<String>,
    git_remote_url: Option<String>,
    git_has_changes: Option<bool>,
    #[serde(default)]
    extra: IndexMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFakeClaudeConfig {
    version: Option<String>,
    build: Option<String>,
    package_version: Option<String>,
    runtime_version: Option<String>,
    timeout: Option<String>,
    os: Option<String>,
    arch: Option<String>,
    betas: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFakeAntigravityConfig {
    style: Option<String>,
    version: Option<String>,
    api_client: Option<String>,
    os_type: Option<String>,
    arch: Option<String>,
    auth_method: Option<String>,
}

pub(super) fn build_fake_config(raw: RawFakeConfig) -> Result<FakeConfig> {
    let identity = raw.identity.unwrap_or_default();
    let clock = raw.clock.unwrap_or_default();
    let codex = raw.codex.unwrap_or_default();
    let claude = raw.claude.unwrap_or_default();
    let antigravity = raw.antigravity.unwrap_or_default();
    let antigravity_style = optional_non_empty("fake.antigravity.style", antigravity.style)?;
    if let Some(style) = antigravity_style.as_deref()
        && !matches!(style, "gateway" | "ide" | "cli")
    {
        bail!("fake.antigravity.style must be gateway, ide, or cli");
    }

    Ok(FakeConfig {
        identity: FakeIdentityConfig {
            installation_id: optional_non_empty(
                "fake.identity.installation_id",
                identity.installation_id,
            )?,
            agent_name: optional_non_empty("fake.identity.agent_name", identity.agent_name)?,
            account_uuid: optional_non_empty("fake.identity.account_uuid", identity.account_uuid)?,
        },
        clock: FakeClockConfig {
            timezone: optional_non_empty("fake.clock.timezone", clock.timezone)?,
            date: optional_non_empty("fake.clock.date", clock.date)?,
        },
        codex: FakeCodexConfig {
            version: optional_non_empty("fake.codex.version", codex.version)?,
            app_version: optional_non_empty("fake.codex.app_version", codex.app_version)?,
            originator: optional_non_empty("fake.codex.originator", codex.originator)?,
            os: optional_non_empty("fake.codex.os", codex.os)?,
            arch: optional_non_empty("fake.codex.arch", codex.arch)?,
            terminal: optional_non_empty("fake.codex.terminal", codex.terminal)?,
            beta_features: codex.beta_features,
            sandbox: optional_non_empty("fake.codex.sandbox", codex.sandbox)?,
            sandbox_mode: optional_non_empty("fake.codex.sandbox_mode", codex.sandbox_mode)?,
            auto_review_enabled: codex.auto_review_enabled,
            node_repl_auto_review_required: codex.node_repl_auto_review_required,
            node_repl_disabled: codex.node_repl_disabled,
            cwd: optional_non_empty("fake.codex.cwd", codex.cwd)?,
            workspace: optional_non_empty("fake.codex.workspace", codex.workspace)?,
            shell: optional_non_empty("fake.codex.shell", codex.shell)?,
            git_commit_hash: optional_non_empty(
                "fake.codex.git_commit_hash",
                codex.git_commit_hash,
            )?,
            git_remote_url: optional_non_empty("fake.codex.git_remote_url", codex.git_remote_url)?,
            git_has_changes: codex.git_has_changes,
            extra: build_fake_extra(codex.extra)?,
        },
        claude: FakeClaudeConfig {
            version: optional_non_empty("fake.claude.version", claude.version)?,
            build: optional_non_empty("fake.claude.build", claude.build)?,
            package_version: optional_non_empty(
                "fake.claude.package_version",
                claude.package_version,
            )?,
            runtime_version: optional_non_empty(
                "fake.claude.runtime_version",
                claude.runtime_version,
            )?,
            timeout: optional_non_empty("fake.claude.timeout", claude.timeout)?,
            os: optional_non_empty("fake.claude.os", claude.os)?,
            arch: optional_non_empty("fake.claude.arch", claude.arch)?,
            betas: claude.betas,
        },
        antigravity: FakeAntigravityConfig {
            style: antigravity_style,
            version: optional_non_empty("fake.antigravity.version", antigravity.version)?,
            api_client: optional_non_empty("fake.antigravity.api_client", antigravity.api_client)?,
            os_type: optional_non_empty("fake.antigravity.os_type", antigravity.os_type)?,
            arch: optional_non_empty("fake.antigravity.arch", antigravity.arch)?,
            auth_method: optional_non_empty(
                "fake.antigravity.auth_method",
                antigravity.auth_method,
            )?,
        },
    })
}

fn build_fake_extra(extra: IndexMap<String, String>) -> Result<IndexMap<String, String>> {
    if extra.len() > MAX_FAKE_EXTRA_ENTRIES {
        bail!("fake.codex.extra may contain at most {MAX_FAKE_EXTRA_ENTRIES} entries");
    }
    for (key, value) in &extra {
        if key.len() > MAX_FAKE_EXTRA_KEY_BYTES || !valid_fake_extra_key(key) {
            bail!("fake.codex.extra keys must be short ASCII identifiers: '{key}'");
        }
        if value.len() > MAX_FAKE_EXTRA_VALUE_BYTES {
            bail!(
                "fake.codex.extra values may contain at most {MAX_FAKE_EXTRA_VALUE_BYTES} bytes: '{key}'"
            );
        }
        if RESERVED_FAKE_EXTRA_KEYS.contains(&key.as_str()) {
            bail!("fake.codex.extra may not declare the reserved key '{key}'");
        }
    }
    Ok(extra)
}

fn valid_fake_extra_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// A declared but blank string is treated as absent, so an empty value is never
/// emitted on the wire by accident.
fn optional_non_empty(label: &str, value: Option<String>) -> Result<Option<String>> {
    value
        .map(|value| required_non_empty(label, value))
        .transpose()
}
