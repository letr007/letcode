use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

const MAX_DETAIL_CHARS: usize = 512 * 1024;
const MAX_FAILURE_CODE_BYTES: usize = 256;
const SENSITIVE_DETAIL_KEYS: &[&str] = &[
    "proxy_authorization",
    "authorization",
    "client_secret",
    "access_token",
    "refresh_token",
    "client_token",
    "api_token",
    "x_api_key",
    "api_key",
    "apikey",
    "id_token",
    "password",
    "passwd",
    "credentials",
    "credential",
    "secret",
    "token",
];
const SENSITIVE_DETAIL_LABELS: &[&str] = &[
    "proxy-authorization",
    "proxy_authorization",
    "proxy authorization",
    "authorization",
    "client-secret",
    "client_secret",
    "client secret",
    "access-token",
    "access_token",
    "access token",
    "refresh-token",
    "refresh_token",
    "refresh token",
    "client-token",
    "client_token",
    "client token",
    "api-token",
    "api_token",
    "api token",
    "x-api-key",
    "x_api_key",
    "x api key",
    "api-key",
    "api_key",
    "api key",
    "apikey",
    "id-token",
    "id_token",
    "id token",
    "password",
    "passwd",
    "credentials",
    "credential",
    "secret",
    "token",
];
const WHITESPACE_SEPARATED_DETAIL_LABELS: &[&str] = &[
    "proxy-authorization",
    "proxy_authorization",
    "proxy authorization",
    "authorization",
    "client-secret",
    "client_secret",
    "client secret",
    "access-token",
    "access_token",
    "access token",
    "refresh-token",
    "refresh_token",
    "refresh token",
    "client-token",
    "client_token",
    "client token",
    "api-token",
    "api_token",
    "api token",
    "x-api-key",
    "x_api_key",
    "x api key",
    "api-key",
    "api_key",
    "api key",
    "apikey",
    "id-token",
    "id_token",
    "id token",
    "password",
    "passwd",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailurePhase {
    Bind,
    Prepare,
    Transport,
    Decode,
    Finish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    InvalidRequest,
    UnsupportedProtocol,
    Authentication,
    RateLimited,
    QuotaExceeded,
    Timeout,
    Http,
    MalformedResponse,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    ChatgptLogin,
    ChatgptLimit,
    IterationLimit,
    ToolLimit,
    QuotaExceeded,
    BillingLimit,
    PolicyViolation,
    Overloaded,
    UnsupportedField,
    MalformedToolArguments,
    RequestTooLarge,
    ContextLimit,
    ModelNotFound,
    InvalidRequest,
    UnsupportedProtocol,
    Authentication,
    RateLimited,
    Timeout,
    Unavailable,
    Connection,
    Rejected,
    MalformedResponse,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFailureSummary {
    pub reason: FailureReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_exhausted_attempts: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryHint {
    Never,
    Retryable,
    RetryAfterSeconds(u64),
}

/// Structured failure metadata. Detail is bounded and credential-redacted.
/// Display remains concise; interactive callers can present `detail` separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFailure {
    pub phase: FailurePhase,
    pub kind: FailureKind,
    pub status: Option<u16>,
    pub code: Option<String>,
    pub retry_hint: RetryHint,
    pub retry_exhausted_attempts: Option<usize>,
    detail: String,
}

impl ModelFailure {
    pub fn summary(&self) -> ModelFailureSummary {
        use FailureReason as Reason;
        let reason = match self.code.as_deref() {
            Some("max_iterations") => Reason::IterationLimit,
            Some("max_tool_calls") => Reason::ToolLimit,
            Some("insufficient_quota") => Reason::QuotaExceeded,
            Some("subscription_sharing_usage_limit_exceeded") => Reason::ChatgptLimit,
            Some("subscription_sharing_invalid_user" | "chatgpt_auth") => Reason::ChatgptLogin,
            Some("subscription_sharing_usage_unavailable") => Reason::Unavailable,
            Some("billing_hard_limit_reached") => Reason::BillingLimit,
            Some("misalignment_policy_violation") => Reason::PolicyViolation,
            Some(
                "overloaded_error"
                | "overloaded"
                | "server_is_overloaded"
                | "insufficient_system_resource",
            ) => Reason::Overloaded,
            Some("unsupported_request_field") => Reason::UnsupportedField,
            Some("malformed_tool_arguments") => Reason::MalformedToolArguments,
            Some("request_too_large" | "request_too_large_error") => Reason::RequestTooLarge,
            Some("context_length_exceeded") => Reason::ContextLimit,
            Some("model_not_found") => Reason::ModelNotFound,
            Some("network_error") => Reason::Connection,
            _ => match self.kind {
                FailureKind::InvalidRequest => Reason::InvalidRequest,
                FailureKind::UnsupportedProtocol => Reason::UnsupportedProtocol,
                FailureKind::Authentication => Reason::Authentication,
                FailureKind::RateLimited => Reason::RateLimited,
                FailureKind::QuotaExceeded => Reason::QuotaExceeded,
                FailureKind::Timeout => Reason::Timeout,
                FailureKind::Http => match self.status {
                    Some(408 | 504) => Reason::Timeout,
                    Some(413) => Reason::RequestTooLarge,
                    Some(500..=599) => Reason::Unavailable,
                    None if self.phase == FailurePhase::Transport => Reason::Connection,
                    _ => Reason::Rejected,
                },
                FailureKind::MalformedResponse => Reason::MalformedResponse,
                FailureKind::Internal => Reason::Internal,
            },
        };
        ModelFailureSummary {
            reason,
            status: self.status,
            retry_exhausted_attempts: self.retry_exhausted_attempts,
        }
    }

    pub fn new(phase: FailurePhase, kind: FailureKind) -> Self {
        Self {
            phase,
            kind,
            status: None,
            code: None,
            retry_hint: RetryHint::Never,
            retry_exhausted_attempts: None,
            detail: String::new(),
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(redact_code(code.into()));
        self
    }

    pub fn with_retry_hint(mut self, retry_hint: RetryHint) -> Self {
        self.retry_hint = retry_hint;
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = redact_detail(detail.into(), &[]);
        self
    }

    pub fn with_detail_redacted(mut self, detail: impl Into<String>, secrets: &[&str]) -> Self {
        self.detail = redact_detail(detail.into(), secrets);
        self
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

fn redact_detail(detail: String, secrets: &[&str]) -> String {
    let (mut detail, structured_json) = redact_json_detail(detail);
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        let json_encoded = serde_json::to_string(secret)
            .ok()
            .and_then(|value| {
                value
                    .strip_prefix('"')?
                    .strip_suffix('"')
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        for candidate in [
            (*secret).to_owned(),
            json_encoded,
            percent_encode(secret, false, false),
            percent_encode(secret, true, false),
            percent_encode(secret, false, true),
            percent_encode(secret, true, true),
        ]
        .into_iter()
        .filter(|candidate| !candidate.is_empty())
        {
            detail = detail.replace(candidate.as_str(), "[redacted]");
        }
    }
    let normalized = detail
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .map(|character| match character {
            '\n' | '\t' => character,
            character if character.is_control() => '�',
            character => character,
        })
        .collect::<String>();
    let mut redacted = if structured_json {
        normalized
    } else {
        redact_labeled_secrets(normalized)
    }
    .trim()
    .to_owned();
    if redacted.chars().count() > MAX_DETAIL_CHARS {
        redacted = redacted.chars().take(MAX_DETAIL_CHARS).collect();
        redacted.push_str("\n[provider detail truncated]");
    }
    redacted
}

fn redact_json_detail(detail: String) -> (String, bool) {
    let Ok(mut value) = serde_json::from_str::<Value>(&detail) else {
        return (detail, false);
    };
    redact_json_value(&mut value);
    (serde_json::to_string(&value).unwrap_or(detail), true)
}

fn redact_json_value(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                if is_sensitive_detail_key(key) {
                    *value = Value::String("[redacted]".into());
                } else {
                    redact_json_value(value);
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(redact_json_value),
        _ => {}
    }
}

fn is_sensitive_detail_key(key: &str) -> bool {
    let normalized = canonical_detail_name(key);
    SENSITIVE_DETAIL_KEYS.contains(&normalized.as_str())
}

fn canonical_detail_name(value: &str) -> String {
    let characters = value.trim().chars().collect::<Vec<_>>();
    let mut normalized = String::new();
    for (index, character) in characters.iter().copied().enumerate() {
        if !character.is_ascii_alphanumeric() {
            if !normalized.is_empty() && !normalized.ends_with('_') {
                normalized.push('_');
            }
            continue;
        }
        let previous = index.checked_sub(1).and_then(|index| characters.get(index));
        let next = characters.get(index + 1);
        let word_boundary = character.is_ascii_uppercase()
            && !normalized.is_empty()
            && !normalized.ends_with('_')
            && (previous.is_some_and(|character| character.is_ascii_lowercase())
                || previous.is_some_and(|character| character.is_ascii_uppercase())
                    && next.is_some_and(|character| character.is_ascii_lowercase()));
        if word_boundary {
            normalized.push('_');
        }
        normalized.push(character.to_ascii_lowercase());
    }
    normalized.trim_matches('_').to_owned()
}

fn redact_labeled_secrets(mut value: String) -> String {
    let mut scan_from = 0;
    while scan_from < value.len() {
        let lower = value.to_ascii_lowercase();
        let Some((_, value_start, whitespace_separated, authorization_label)) =
            SENSITIVE_DETAIL_LABELS
                .iter()
                .filter_map(|key| {
                    let mut search_from = scan_from;
                    while let Some(relative) = lower[search_from..].find(key) {
                        let start = search_from + relative;
                        let before = lower[..start].chars().next_back();
                        if before.is_some_and(|character| {
                            character.is_ascii_alphanumeric() || character == '_'
                        }) {
                            search_from = start + key.len();
                            continue;
                        }
                        let key_end = start + key.len();
                        let mut cursor = key_end;
                        while let Some(character) = lower[cursor..].chars().next() {
                            if matches!(character, '"' | '\'') {
                                cursor += character.len_utf8();
                            } else {
                                break;
                            }
                        }
                        if lower[cursor..].starts_with(':') || lower[cursor..].starts_with('=') {
                            let whitespace_separated =
                                WHITESPACE_SEPARATED_DETAIL_LABELS.contains(key);
                            let authorization_label = matches!(
                                *key,
                                "proxy-authorization"
                                    | "proxy_authorization"
                                    | "proxy authorization"
                                    | "authorization"
                            );
                            return Some((
                                start,
                                cursor + 1,
                                whitespace_separated,
                                authorization_label,
                            ));
                        }
                        if WHITESPACE_SEPARATED_DETAIL_LABELS.contains(key) {
                            let mut value_start = key_end;
                            while let Some(character) = lower[value_start..].chars().next() {
                                if character.is_ascii_whitespace() {
                                    value_start += character.len_utf8();
                                } else {
                                    break;
                                }
                            }
                            if value_start > key_end {
                                let authorization_label = matches!(
                                    *key,
                                    "proxy-authorization"
                                        | "proxy_authorization"
                                        | "proxy authorization"
                                        | "authorization"
                                );
                                return Some((start, value_start, true, authorization_label));
                            }
                        }
                        search_from = key_end;
                    }
                    None
                })
                .min_by_key(|(start, _, _, _)| *start)
        else {
            break;
        };

        let mut value_start = value_start;
        while let Some(character) = value[value_start..].chars().next() {
            if character.is_ascii_whitespace() {
                value_start += character.len_utf8();
            } else {
                break;
            }
        }
        let quote = value[value_start..]
            .chars()
            .next()
            .filter(|character| matches!(character, '"' | '\''));
        if let Some(quote) = quote {
            value_start += quote.len_utf8();
        }
        let value_end = if whitespace_separated && quote.is_none() {
            whitespace_secret_end(&value, value_start, authorization_label)
        } else {
            value[value_start..]
                .char_indices()
                .find_map(|(offset, character)| {
                    let quoted_end = quote.is_some_and(|quote| character == quote);
                    let unquoted_end = quote.is_none()
                        && matches!(character, '\n' | ',' | ';' | '&' | '<' | '>' | '}' | ']');
                    (quoted_end || unquoted_end).then_some(value_start + offset)
                })
                .unwrap_or(value.len())
        };
        value.replace_range(value_start..value_end, "[redacted]");
        scan_from = value_start + "[redacted]".len();
    }
    value
}

fn whitespace_secret_end(value: &str, start: usize, authorization_label: bool) -> usize {
    let line_end = value[start..]
        .char_indices()
        .find_map(|(offset, character)| (character == '\n').then_some(start + offset))
        .unwrap_or(value.len());
    if !authorization_label {
        return value[start..line_end]
            .char_indices()
            .find_map(|(offset, character)| {
                character.is_ascii_whitespace().then_some(start + offset)
            })
            .unwrap_or(line_end);
    }
    let first_end = value[start..]
        .char_indices()
        .find_map(|(offset, character)| {
            (character.is_ascii_whitespace()
                || matches!(character, ',' | ';' | '&' | '<' | '>' | '}' | ']'))
            .then_some(start + offset)
        })
        .unwrap_or(value.len());
    if !authorization_label
        || !matches!(
            value[start..first_end].to_ascii_lowercase().as_str(),
            "bearer" | "basic" | "token" | "apikey" | "api-key"
        )
    {
        return first_end;
    }

    let mut credential_start = first_end;
    while let Some(character) = value[credential_start..].chars().next() {
        if character.is_ascii_whitespace() {
            credential_start += character.len_utf8();
        } else {
            break;
        }
    }
    value[credential_start..]
        .char_indices()
        .find_map(|(offset, character)| {
            (character.is_ascii_whitespace()
                || matches!(character, ',' | ';' | '&' | '<' | '>' | '}' | ']'))
            .then_some(credential_start + offset)
        })
        .unwrap_or(value.len())
}

fn percent_encode(value: &str, form: bool, lowercase: bool) -> String {
    const UPPER_HEX: &[u8; 16] = b"0123456789ABCDEF";
    const LOWER_HEX: &[u8; 16] = b"0123456789abcdef";
    let hex = if lowercase { LOWER_HEX } else { UPPER_HEX };
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else if form && byte == b' ' {
            encoded.push('+');
        } else {
            encoded.push('%');
            encoded.push(hex[(byte >> 4) as usize] as char);
            encoded.push(hex[(byte & 0x0f) as usize] as char);
        }
    }
    encoded
}

fn redact_code(code: String) -> String {
    let code = code.trim();
    if !code.is_empty()
        && code.len() <= MAX_FAILURE_CODE_BYTES
        && code.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        code.to_owned()
    } else {
        "[redacted]".to_owned()
    }
}

impl fmt::Display for ModelFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "model {:?} failure during {:?}", self.kind, self.phase)?;
        if let Some(status) = self.status {
            write!(f, " (status {status})")?;
        }
        if let Some(code) = &self.code {
            write!(f, ", code {code}")?;
        }
        write!(f, ", retry hint {:?}", self.retry_hint)
    }
}

impl std::error::Error for ModelFailure {}
