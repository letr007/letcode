use super::RetryHint;
use std::error::Error;

use reqwest::StatusCode;

/// Provider-neutral Retry-After conversion for model runtime failures.
pub fn retry_hint_from_headers(headers: &reqwest::header::HeaderMap) -> RetryHint {
    let Some(value) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
    else {
        return RetryHint::Retryable;
    };
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return RetryHint::RetryAfterSeconds(seconds);
    }
    if let Ok(at) = httpdate::parse_http_date(value.trim())
        && let Ok(delay) = at.duration_since(std::time::SystemTime::now())
    {
        return RetryHint::RetryAfterSeconds(delay.as_secs());
    }
    RetryHint::Retryable
}

pub(crate) fn is_retryable_reqwest_error(error: &reqwest::Error) -> bool {
    if let Some(status) = error.status() {
        return is_retryable_http_status(status);
    }
    if error.is_builder() || error.is_redirect() {
        return false;
    }
    if error.is_decode() {
        return error_chain_has_transient_message(error);
    }
    error.is_timeout() || error.is_connect() || error.is_body() || error.is_request()
}

pub(crate) fn is_retryable_http_status(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn is_transient_error_message(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "timeout",
        "timed out",
        "connection",
        "connect",
        "reset",
        "closed",
        "eof",
        "broken pipe",
        "incomplete message",
        "transport",
        "http2",
        "h2",
        "temporary",
        "temporarily",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

pub(crate) fn is_retryable_provider_error_message(message: &str) -> bool {
    is_transient_error_message(message) || content_has_gateway_or_upstream_signal(message)
}

pub(crate) fn is_transient_stream_decode_error_message(message: &str) -> bool {
    is_retryable_provider_error_message(message) || {
        let message = message.to_ascii_lowercase();
        [
            "unexpected eof",
            "end of file",
            "eof while parsing",
            "unterminated",
            "incomplete",
            "error decoding response body",
            "error decoding",
            "unexpected end of file",
        ]
        .iter()
        .any(|needle| message.contains(needle))
    }
}

fn content_has_gateway_or_upstream_signal(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "bad gateway",
        "gateway timeout",
        "service unavailable",
        "upstream",
        "502",
        "503",
        "504",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn error_chain_has_transient_message(error: &(dyn Error + 'static)) -> bool {
    if is_transient_stream_decode_error_message(&error.to_string()) {
        return true;
    }
    let mut source = error.source();
    while let Some(error) = source {
        if is_transient_stream_decode_error_message(&error.to_string()) {
            return true;
        }
        source = error.source();
    }
    false
}

#[cfg(test)]
#[path = "../../tests/internal/model/retry/retry_tests.rs"]
mod tests;
