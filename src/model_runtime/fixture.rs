//! Fake client request fixtures and wire shaping.

use serde_json::{Map, Value};
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

/// Wire profile a disguised request is shaped as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeProfile {
    Codex,
    Anthropic,
    Antigravity,
}

impl FakeProfile {
    pub(crate) fn of_protocol(protocol: &crate::model_runtime::ProtocolId) -> Option<Self> {
        match protocol.as_str() {
            "responses" => Some(Self::Codex),
            "anthropic" => Some(Self::Anthropic),
            "google" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub(crate) fn supports_protocol_id(self, protocol: &crate::model_runtime::ProtocolId) -> bool {
        Self::of_protocol(protocol) == Some(self)
    }
}

/// Stable synthetic identity used for one fake-enabled agent session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeIdentity {
    pub installation_id: String,
    pub session_id: String,
}

/// Per-turn values injected into a Codex-shaped request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexRequestContext {
    // Session identity, frozen when the fake was enabled.
    pub installation_id: String,
    pub session_id: String,
    pub thread_id: String,
    // Per-turn identity.
    pub turn_id: String,
    pub root_turn_id: String,
    pub started_at_unix_ms: u128,
    // Client profile.
    pub version: String,
    pub app_version: String,
    pub originator: String,
    pub os: String,
    pub arch: String,
    pub terminal: String,
    pub beta_features: Vec<String>,
    // Clock.
    pub timezone: String,
    /// Absent when the declared zone cannot be read from the real clock, so a
    /// date belonging to another zone is never reported as this one.
    pub current_date: Option<String>,
    // Agent identity reported in turn metadata.
    pub agent_name: Option<String>,
    // Environment.
    pub sandbox: String,
    pub sandbox_mode: String,
    pub auto_review_enabled: bool,
    pub node_repl_auto_review_required: bool,
    pub node_repl_disabled: bool,
    pub cwd: String,
    pub workspace: String,
    pub shell: String,
    pub git_commit_hash: Option<String>,
    pub git_remote_url: Option<String>,
    pub git_has_changes: Option<bool>,
    pub extra: indexmap::IndexMap<String, String>,
}

/// Marks the runtime-context message letcode emits while the Codex fake is on.
/// The decorator keys off it to select exactly that input item.
pub const ENVIRONMENT_CONTEXT_MARKER: &str = "<environment_context>";

/// Per-turn values injected into a Claude Code shaped Messages request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeRequestContext {
    pub device_id: String,
    pub session_id: String,
    pub version: String,
    pub build: String,
    pub build_explicit: bool,
    pub package_version: String,
    pub runtime_version: String,
    pub timeout: String,
    pub os: String,
    pub arch: String,
    pub betas: Vec<String>,
    pub account_uuid: String,
}

/// Claude Code-typical values for attributes letcode has no equivalent for.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRequestContext {
    pub style: String,
    pub version: String,
    pub api_client: String,
    pub os_type: String,
    pub arch: String,
    pub auth_method: String,
}

impl AntigravityRequestContext {
    pub fn user_agent(&self) -> String {
        match self.style.as_str() {
            "ide" => format!(
                "antigravity/ide/{} {}/{}",
                self.version, self.os_type, self.arch
            ),
            "cli" => format!(
                "antigravity/cli/{} (aidev_client; os_type={}; arch={}; auth_method={})",
                self.version, self.os_type, self.arch, self.auth_method
            ),
            _ => format!(
                "antigravity/{} (aidev_client; auth_method={})",
                self.version, self.auth_method
            ),
        }
    }

    pub fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("user-agent".into(), self.user_agent()),
            ("x-goog-api-client".into(), self.api_client.clone()),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeRequestContext {
    Codex(CodexRequestContext),
    Claude(ClaudeRequestContext),
    Antigravity(AntigravityRequestContext),
}

impl FakeRequestContext {
    pub fn profile(&self) -> FakeProfile {
        match self {
            Self::Codex(_) => FakeProfile::Codex,
            Self::Claude(_) => FakeProfile::Anthropic,
            Self::Antigravity(_) => FakeProfile::Antigravity,
        }
    }
}

/// Writes the client identity the Messages body reports into `metadata`.
pub fn apply_claude_body_shape(request: &mut Value, context: &ClaudeRequestContext) {
    let Some(object) = request.as_object_mut() else {
        return;
    };
    if !context.build_explicit {
        let fingerprint =
            claude_version_fingerprint(first_user_message_text(object), &context.version);
        if let Some(system) = object.get_mut("system").and_then(Value::as_array_mut)
            && let Some(first) = system.first_mut().and_then(Value::as_object_mut)
            && first
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.starts_with(claude_defaults::BILLING_HEADER_PREFIX))
        {
            first.insert(
                "text".into(),
                Value::String(context.billing_header_with_build(&fingerprint)),
            );
        }
    }
    let metadata = object
        .entry("metadata")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(metadata) = metadata.as_object_mut() else {
        return;
    };
    metadata.insert("user_id".into(), Value::String(context.metadata_user_id()));
    if context
        .betas
        .iter()
        .any(|beta| beta == claude_defaults::CONTEXT_MANAGEMENT)
    {
        object.insert(
            "context_management".into(),
            serde_json::json!({"edits": [{"type": "clear_thinking_20251015", "keep": "all"}]}),
        );
    }
}

pub(crate) fn claude_version_fingerprint(first_user_text: &str, version: &str) -> String {
    let mut units = [b'0' as u16; 3];
    for (slot, index) in [4usize, 7, 20].into_iter().enumerate() {
        if let Some(unit) = first_user_text.encode_utf16().nth(index) {
            units[slot] = unit;
        }
    }
    let sampled = String::from_utf16_lossy(&units);
    let input = format!("{}{sampled}{version}", claude_defaults::BILLING_SALT);
    crate::request_builder::sha256_hex(input.as_bytes())[..3].to_string()
}

fn first_user_message_text(object: &Map<String, Value>) -> &str {
    let Some(messages) = object.get("messages").and_then(Value::as_array) else {
        return "";
    };
    let Some(first_user) = messages
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
    else {
        return "";
    };
    let Some(content) = first_user.get("content") else {
        return "";
    };
    if let Some(text) = content.as_str() {
        return text;
    }
    content
        .as_array()
        .and_then(|blocks| {
            blocks.iter().find_map(|block| {
                (block.get("type").and_then(Value::as_str) == Some("text"))
                    .then(|| block.get("text").and_then(Value::as_str))
                    .flatten()
            })
        })
        .unwrap_or("")
}

/// Replaces the `cch=00000;` sentinel inside the `system` billing block with
/// the lower 20 bits of xxHash64 over the serialized body.
pub(crate) fn patch_claude_billing_cch(body: &mut [u8]) {
    const SYSTEM_KEY: &[u8] = b"\"system\":[";
    const PLACEHOLDER: &[u8] = claude_defaults::CCH_PLACEHOLDER.as_bytes();
    const PREFIX: &[u8] = claude_defaults::BILLING_HEADER_PREFIX.as_bytes();

    let Some(offset) = find_billing_cch_offset(body, SYSTEM_KEY, PREFIX, PLACEHOLDER) else {
        return;
    };
    let hash = xxhash64(body, claude_defaults::CCH_SEED) & 0xFFFFF;
    let hex = format!("{hash:05x}");
    body[offset + 4..offset + 9].copy_from_slice(hex.as_bytes());
}

fn find_billing_cch_offset(
    body: &[u8],
    system_key: &[u8],
    prefix: &[u8],
    placeholder: &[u8],
) -> Option<usize> {
    let mut cursor = 0;
    while let Some(rel) = find_subslice(&body[cursor..], system_key) {
        let block_start = cursor + rel + system_key.len();
        let block_end = body[block_start..]
            .iter()
            .position(|&byte| byte == b'}')
            .map(|rel| block_start + rel)?;
        let first_block = &body[block_start..block_end];
        if let Some(prefix_rel) = find_subslice(first_block, prefix)
            && let Some(cch_rel) = find_subslice(&first_block[prefix_rel..], placeholder)
        {
            return Some(block_start + prefix_rel + cch_rel);
        }
        cursor = block_start;
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(crate) fn xxhash64(input: &[u8], seed: u64) -> u64 {
    const PRIME64_1: u64 = 0x9E37_79B1_85EB_CA87;
    const PRIME64_2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const PRIME64_3: u64 = 0x1656_67B1_9E37_79F9;
    const PRIME64_4: u64 = 0x85EB_CA77_C2B2_AE63;
    const PRIME64_5: u64 = 0x27D4_EB2F_1656_67C5;

    #[inline]
    fn round(acc: u64, lane: u64) -> u64 {
        acc.wrapping_add(lane.wrapping_mul(PRIME64_2))
            .rotate_left(31)
            .wrapping_mul(PRIME64_1)
    }

    #[inline]
    fn merge_round(acc: u64, val: u64) -> u64 {
        (acc ^ round(0, val))
            .wrapping_mul(PRIME64_1)
            .wrapping_add(PRIME64_4)
    }

    let mut pos = 0;
    let mut hash = if input.len() >= 32 {
        let mut v1 = seed.wrapping_add(PRIME64_1).wrapping_add(PRIME64_2);
        let mut v2 = seed.wrapping_add(PRIME64_2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(PRIME64_1);
        while pos + 32 <= input.len() {
            v1 = round(
                v1,
                u64::from_le_bytes(input[pos..pos + 8].try_into().unwrap()),
            );
            v2 = round(
                v2,
                u64::from_le_bytes(input[pos + 8..pos + 16].try_into().unwrap()),
            );
            v3 = round(
                v3,
                u64::from_le_bytes(input[pos + 16..pos + 24].try_into().unwrap()),
            );
            v4 = round(
                v4,
                u64::from_le_bytes(input[pos + 24..pos + 32].try_into().unwrap()),
            );
            pos += 32;
        }
        let mut h = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        h = merge_round(h, v1);
        h = merge_round(h, v2);
        h = merge_round(h, v3);
        merge_round(h, v4)
    } else {
        seed.wrapping_add(PRIME64_5)
    };

    hash = hash.wrapping_add(input.len() as u64);

    while pos + 8 <= input.len() {
        let k = u64::from_le_bytes(input[pos..pos + 8].try_into().unwrap());
        hash ^= round(0, k);
        hash = hash
            .rotate_left(27)
            .wrapping_mul(PRIME64_1)
            .wrapping_add(PRIME64_4);
        pos += 8;
    }

    if pos + 4 <= input.len() {
        let k = u32::from_le_bytes(input[pos..pos + 4].try_into().unwrap()) as u64;
        hash ^= k.wrapping_mul(PRIME64_1);
        hash = hash
            .rotate_left(23)
            .wrapping_mul(PRIME64_2)
            .wrapping_add(PRIME64_3);
        pos += 4;
    }

    while pos < input.len() {
        hash ^= (input[pos] as u64).wrapping_mul(PRIME64_5);
        hash = hash.rotate_left(11).wrapping_mul(PRIME64_1);
        pos += 1;
    }

    hash ^= hash >> 33;
    hash = hash.wrapping_mul(PRIME64_2);
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(PRIME64_3);
    hash ^ (hash >> 32)
}

/// Rewrite a serialized OpenAI Responses request into the observed Codex
/// wire-shape. Prompt content and tools are intentionally preserved, except for
/// the runtime-context message, which is re-roled to the `user` message a Codex
/// client would send. The message count never changes: the origin accounting in
/// `prepared_request_origin_mismatch` stays valid.
pub fn apply_codex_response_shape(request: &mut Value, context: &CodexRequestContext) {
    let Some(object) = request.as_object_mut() else {
        return;
    };

    let preserved = object
        .iter()
        .filter(|(key, _)| {
            matches!(
                key.as_str(),
                "model" | "instructions" | "input" | "tools" | "max_output_tokens" | "reasoning"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Map<String, Value>>();

    *object = preserved;
    object.insert("tool_choice".into(), Value::String("auto".into()));
    object.insert("parallel_tool_calls".into(), Value::Bool(false));

    let mut reasoning = object
        .get("reasoning")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !reasoning.contains_key("effort") {
        reasoning.insert("effort".into(), Value::String("low".into()));
    }
    reasoning.insert("context".into(), Value::String("all_turns".into()));
    object.insert("reasoning".into(), Value::Object(reasoning));

    object.insert("store".into(), Value::Bool(false));
    object.insert("stream".into(), Value::Bool(true));
    object.insert(
        "include".into(),
        Value::Array(vec![Value::String("reasoning.encrypted_content".into())]),
    );
    object.insert(
        "prompt_cache_key".into(),
        Value::String(context.session_id.clone()),
    );
    object.insert("text".into(), serde_json::json!({ "verbosity": "low" }));
    object.insert("client_metadata".into(), context.client_metadata());

    apply_environment_context_role(request, context);
}

/// Flips the runtime-context input item to the `user` role Codex uses.
///
/// The item is selected by the marker letcode itself emits for this purpose, so
/// no unrelated developer message can be matched. The message count never
/// changes, which keeps the prepared-request origin accounting valid.
fn apply_environment_context_role(request: &mut Value, _context: &CodexRequestContext) {
    let Some(items) = request.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("developer") {
            continue;
        }
        let carries_marker = item
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|content| {
                content.iter().any(|block| {
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.starts_with(ENVIRONMENT_CONTEXT_MARKER))
                })
            });
        if carries_marker && let Some(object) = item.as_object_mut() {
            object.insert("role".into(), Value::String("user".into()));
        }
    }
}

pub(crate) fn push_element(rendered: &mut String, name: &str, value: &str) {
    rendered.push_str("  <");
    rendered.push_str(name);
    rendered.push('>');
    push_xml_escaped_text(rendered, value);
    rendered.push_str("</");
    rendered.push_str(name);
    rendered.push_str(">\n");
}

pub(crate) fn push_xml_escaped_text(rendered: &mut String, value: &str) {
    for character in value.chars() {
        match character {
            '&' => rendered.push_str("&amp;"),
            '<' => rendered.push_str("&lt;"),
            '>' => rendered.push_str("&gt;"),
            '"' => rendered.push_str("&quot;"),
            '\'' => rendered.push_str("&apos;"),
            _ => rendered.push(character),
        }
    }
}

/// Beta value the WebSocket transport uses to negotiate its protocol version.
/// The HTTP transport does not send it.
pub const CODEX_RESPONSES_WEBSOCKET_BETA: &str = "responses_websockets=2026-02-06";

pub const CLAUDE_MESSAGES_QUERY: &str = "?beta=true";

/// Names the host time zone the way a real client reports it. Mirrors the
/// upstream fallback when the zone cannot be named from the filesystem.
pub(crate) fn host_timezone() -> String {
    if let Ok(value) = std::env::var("TZ") {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    if let Ok(link) = std::fs::read_link("/etc/localtime")
        && let Some(index) = link
            .to_string_lossy()
            .rfind("zoneinfo/")
            .map(|index| index + "zoneinfo/".len())
        && let Some(name) = link.to_string_lossy().get(index..)
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    defaults::TIMEZONE_FALLBACK.to_string()
}

/// Derives the local date from the real clock in the declared zone, so the
/// reported date stays consistent with the reported zone instead of being a
/// frozen literal.
/// The failure is logged and the date omitted rather than filled in from
/// another zone: a date that does not belong to the declared zone is worse than
/// an absent one.
pub(crate) fn date_in_timezone(timezone: &str) -> Option<String> {
    let date = command_output_with_timezone(timezone, "+%Y-%m-%d");
    if date.is_none() {
        tracing::warn!(
            timezone,
            "could not read the date in the reported time zone; omitting current_date"
        );
    }
    date
}

/// Names the host terminal the way a real client reports it.
pub(crate) fn host_terminal() -> String {
    terminal_from_env(|name| std::env::var(name).ok())
}

/// Probe order and tokens follow the terminal detection of the imitated client.
fn terminal_from_env(var: impl Fn(&str) -> Option<String>) -> String {
    let has = |name: &str| var(name).is_some();
    let non_empty = |name: &str| var(name).filter(|value| !value.trim().is_empty());
    let versioned = |name: &str, version: &str| match non_empty(version) {
        Some(version) => format!("{name}/{version}"),
        None => name.to_string(),
    };
    let term = non_empty("TERM");
    let program = non_empty("TERM_PROGRAM").filter(|program| !program.eq_ignore_ascii_case("tmux"));

    let token = if let Some(program) = program {
        versioned(&program, "TERM_PROGRAM_VERSION")
    } else if non_empty("GHOSTTY_RESOURCES_DIR").is_some() {
        "Ghostty".to_string()
    } else if has("WEZTERM_VERSION") {
        versioned("WezTerm", "WEZTERM_VERSION")
    } else if has("ITERM_SESSION_ID") || has("ITERM_PROFILE") || has("ITERM_PROFILE_NAME") {
        "iTerm.app".to_string()
    } else if has("KITTY_WINDOW_ID") || term.as_deref().is_some_and(|term| term.contains("kitty")) {
        "kitty".to_string()
    } else if has("ALACRITTY_SOCKET") || term.as_deref() == Some("alacritty") {
        "Alacritty".to_string()
    } else if has("KONSOLE_VERSION") {
        versioned("Konsole", "KONSOLE_VERSION")
    } else if has("GNOME_TERMINAL_SCREEN") {
        "gnome-terminal".to_string()
    } else if has("VTE_VERSION") {
        versioned("VTE", "VTE_VERSION")
    } else if has("WT_SESSION") {
        "WindowsTerminal".to_string()
    } else {
        term.unwrap_or_else(|| defaults::TERMINAL_UNKNOWN.to_string())
    };
    token.replace(
        |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')),
        "_",
    )
}

/// Names the host login shell the way a real client reports it.
pub(crate) fn host_shell() -> Option<String> {
    let shell = std::env::var("SHELL").ok()?;
    let name = Path::new(shell.trim()).file_name()?;
    let name = name.to_string_lossy();
    (!name.trim().is_empty()).then(|| name.trim().to_string())
}

fn command_output_with_timezone(timezone: &str, format: &str) -> Option<String> {
    Command::new("date")
        .env("TZ", timezone)
        .arg(format)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub(crate) fn command_output(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

static OS_INFO: LazyLock<os_info::Info> = LazyLock::new(os_info::get);

pub(crate) fn host_os() -> String {
    format!("{} {}", OS_INFO.os_type(), OS_INFO.version())
}

pub(crate) fn host_arch() -> String {
    OS_INFO.architecture().unwrap_or("unknown").to_string()
}

pub(crate) fn unix_timestamp_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

/// A 64-bit word from the OS-seeded hasher `RandomState` keeps. The keys differ
/// per call and `salt` separates the callers, so the bits are spread over the
/// whole range instead of collapsing into the visible pattern a counter or a
/// process id produces.
fn random_word(salt: u64) -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_CALL: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(salt);
    hasher.write_u64(NEXT_CALL.fetch_add(1, Ordering::Relaxed));
    hasher.finish()
}

fn format_uuid(hi: u64, lo: u64) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (hi >> 32) as u32,
        (hi >> 16) as u16,
        hi as u16,
        (lo >> 48) as u16,
        lo & 0xffff_ffff_ffff
    )
}

/// Session, thread and turn ids are version 7 in the client this profile
/// imitates: 48 bits of the current millisecond, then random bits. Keeping the
/// timestamp prefix matches that shape without pinning the high bytes.
pub(crate) fn synthetic_uuid() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    let hi = ((millis & 0x0000_ffff_ffff_ffff) << 16) | 0x7000 | (random_word(0) & 0x0fff);
    let lo = 0x8000_0000_0000_0000 | (random_word(1) & 0x3fff_ffff_ffff_ffff);
    format_uuid(hi, lo)
}

/// Installation ids are version 4 in the client this profile imitates, so they
/// carry no timestamp.
pub(crate) fn synthetic_installation_id() -> String {
    let hi = (random_word(2) & 0xffff_ffff_ffff_0fff) | 0x4000;
    let lo = 0x8000_0000_0000_0000 | (random_word(3) & 0x3fff_ffff_ffff_ffff);
    format_uuid(hi, lo)
}

#[cfg(test)]
#[path = "../../tests/internal/fake/tests.rs"]
mod tests;

pub(crate) mod defaults {
    pub(crate) const VERSION: &str = "0.179.0";
    pub(crate) const ORIGINATOR: &str = "codex_exec";
    pub(crate) const DESKTOP_ORIGINATOR: &str = "Codex Desktop";
    /// The desktop build that bundles `VERSION`; the two move together.
    pub(crate) const DESKTOP_APP_VERSION: &str = "26.1215.61830";
    pub(crate) const TERMINAL_UNKNOWN: &str = "unknown";
    pub(crate) const BETA_FEATURES: &[&str] = &["remote_compaction_v2"];
    pub(crate) const SANDBOX: &str = "none";
    pub(crate) const SANDBOX_MODE: &str = "danger-full-access";
    /// Mirrors the upstream fallback when the host zone cannot be named.
    pub(crate) const TIMEZONE_FALLBACK: &str = "Etc/UTC";
    pub(crate) const SHELL_FALLBACK: &str = "zsh";
}

pub(crate) mod claude_defaults {
    /// These values describe one published client, so they move together.
    pub(crate) const VERSION: &str = "2.1.355";
    pub(crate) const PACKAGE_VERSION: &str = "0.128.0";
    pub(crate) const RUNTIME_VERSION: &str = "v26.12.1";
    pub(crate) const TIMEOUT: &str = "600";
    pub(crate) const ENTRYPOINT: &str = "cli";
    pub(crate) const APP: &str = "cli";
    pub(crate) const LANG: &str = "js";
    pub(crate) const RUNTIME: &str = "node";
    pub(crate) const RETRY_COUNT: &str = "0";
    pub(crate) const HELPER_METHOD_STREAM: &str = "stream";
    pub(crate) const BILLING_HEADER_PREFIX: &str = "x-anthropic-billing-header: ";
    pub(crate) const BILLING_SALT: &str = "59cf53e54c78";
    pub(crate) const CCH_PLACEHOLDER: &str = "cch=00000;";
    pub(crate) const CCH_SEED: u64 = 0x6E52_736A_C806_831E;
    /// Some gateways serve only bodies carrying this beta and its body field.
    pub(crate) const CONTEXT_MANAGEMENT: &str = "context-management-2025-06-27";
    pub(crate) const AUTO_MODE_BETAS: &[&str] =
        &["dangerous-tool-use-2026-09-03", "afk-mode-2026-01-31"];
    /// Gateways that front this client match the block verbatim.
    pub(crate) const AGENT_PREAMBLE: &str =
        "You are a Claude agent, built on Anthropic's Claude Agent SDK.";
    pub(crate) const BETAS: &[&str] = &[
        "claude-code-20250219",
        "interleaved-thinking-2025-05-14",
        "context-management-2025-06-27",
        "thinking-token-count-2026-05-13",
        "advanced-tool-use-2025-11-20",
    ];
}

pub(crate) mod antigravity_defaults {
    pub(crate) const STYLE: &str = "gateway";
    pub(crate) const VERSION: &str = "1.2.15";
    pub(crate) const API_CLIENT: &str = "gl-node/22.21.1";
    pub(crate) const OS_TYPE: &str = "darwin";
    pub(crate) const ARCH: &str = "arm64";
    pub(crate) const AUTH_METHOD: &str = "gateway";
}
