use crate::model_runtime::{FailureKind, FailurePhase, ModelFailure, RetryHint};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(super) fn require_generation(
    requested: bool,
    supported: bool,
    field: &str,
) -> Result<(), ModelFailure> {
    if requested && !supported {
        return Err(unsupported(
            field,
            "requested generation feature is not supported",
        ));
    }
    Ok(())
}

/// The route declares which structured-output contracts it supports; a request
/// asking for a contract the route did not declare fails in prepare.
pub(super) fn require_declared_structured_output(
    requested: crate::model_runtime::StructuredOutputSupport,
    supported: Option<crate::model_runtime::StructuredOutputSupport>,
) -> Result<(), ModelFailure> {
    if supported.is_some_and(|supported| supported.supports(requested)) {
        return Ok(());
    }
    Err(unsupported(
        "structured_output",
        &format!("{} capability is disabled", requested.as_str()),
    ))
}

pub(super) fn unsupported(field: &str, detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
        .with_code("unsupported_request_field")
        .with_detail(format!("{field}: {detail}"))
}

pub(super) fn decode_openai_http_error(
    status: u16,
    body: &[u8],
    retry_hint: RetryHint,
) -> Option<ModelFailure> {
    let envelope = serde_json::from_slice::<ResponsesHttpErrorEnvelope>(body).ok()?;
    let ResponsesHttpErrorEnvelope {
        mut error,
        status: _,
        code,
        message,
    } = envelope;
    let effective_status = Some(Value::from(status));
    if error.is_none() {
        error = (code.is_some() || message.is_some() || effective_status.is_some()).then_some(
            ResponsesError {
                status: effective_status.clone(),
                code,
                message,
                ..ResponsesError::default()
            },
        );
    } else if let Some(value) = error.as_mut()
        && value.status.is_none()
    {
        value.status = effective_status;
    }
    let mut failure = error_failure(FailurePhase::Transport, error);
    failure.status = Some(status);
    let misalignment = failure.code.as_deref() == Some("misalignment_policy_violation");
    failure.kind = if misalignment {
        FailureKind::InvalidRequest
    } else {
        match status {
            401 | 403 => FailureKind::Authentication,
            429 => FailureKind::RateLimited,
            _ => FailureKind::Http,
        }
    };
    failure.retry_hint = if misalignment
        || matches!(
            failure.code.as_deref(),
            Some("insufficient_quota" | "billing_hard_limit_reached")
        ) {
        RetryHint::Never
    } else if status == 429 || status >= 500 {
        retry_hint
    } else {
        RetryHint::Never
    };
    if !body.is_empty() {
        failure = failure.with_detail(String::from_utf8_lossy(body).into_owned());
    }
    Some(failure)
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(super) struct ResponsesHttpErrorEnvelope {
    #[serde(default)]
    pub(super) error: Option<ResponsesError>,
    #[serde(default, alias = "status_code")]
    pub(super) status: Option<Value>,
    #[serde(default)]
    pub(super) code: Option<Value>,
    #[serde(default)]
    pub(super) message: Option<Value>,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(super) struct ResponsesError {
    #[serde(default, alias = "status_code")]
    pub(super) status: Option<Value>,
    #[serde(rename = "type", default)]
    pub(super) error_type: Option<Value>,
    #[serde(default)]
    pub(super) code: Option<Value>,
    #[serde(default)]
    pub(super) message: Option<Value>,
    #[serde(default)]
    pub(super) param: Option<String>,
    #[serde(default)]
    pub(super) detail: Option<Value>,
}

pub(super) fn response_error_string(value: Option<Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(value)) => value,
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(value) if !value.is_null() => value.to_string(),
        _ => fallback.to_owned(),
    }
}

pub(super) fn response_error_status(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
}

pub(super) fn error_failure(phase: FailurePhase, error: Option<ResponsesError>) -> ModelFailure {
    let error = error.unwrap_or_default();
    let code = response_error_string(error.code.or(error.error_type), "provider_error");
    let normalized = code.to_ascii_lowercase();
    let status = error
        .status
        .as_ref()
        .and_then(response_error_status)
        .or_else(|| {
            normalized
                .strip_prefix("http_")
                .and_then(|value| value.parse::<u16>().ok())
                .or_else(|| normalized.parse::<u16>().ok())
        });
    let kind = if normalized == "misalignment_policy_violation" {
        FailureKind::InvalidRequest
    } else if status == Some(429)
        || normalized.contains("rate_limit")
        || normalized.contains("too_many_requests")
    {
        FailureKind::RateLimited
    } else if status == Some(401)
        || status == Some(403)
        || normalized.contains("auth")
        || normalized.contains("api_key")
        || normalized.contains("unauthorized")
    {
        FailureKind::Authentication
    } else if normalized.contains("timeout") {
        FailureKind::Timeout
    } else {
        FailureKind::Http
    };
    let transient_code = matches!(
        normalized.as_str(),
        "server_error"
            | "internal_error"
            | "service_unavailable"
            | "temporarily_unavailable"
            | "overloaded"
            | "server_is_overloaded"
            | "bad_gateway"
            | "gateway_timeout"
            | "previous_response_not_found"
    );
    let retry_hint = match kind {
        _ if matches!(
            normalized.as_str(),
            "misalignment_policy_violation" | "insufficient_quota" | "billing_hard_limit_reached"
        ) =>
        {
            RetryHint::Never
        }
        FailureKind::RateLimited | FailureKind::Timeout => RetryHint::Retryable,
        FailureKind::Http if status.is_some_and(|value| value >= 500) || transient_code => {
            RetryHint::Retryable
        }
        _ => RetryHint::Never,
    };
    let detail = error
        .message
        .map(|value| response_error_string(Some(value), ""))
        .filter(|value| !value.is_empty())
        .or(error.param)
        .or_else(|| error.detail.map(|value| value.to_string()))
        .unwrap_or_else(|| "provider reported a Responses error".into());
    let failure = ModelFailure::new(phase, kind)
        .with_code(code)
        .with_retry_hint(retry_hint)
        .with_detail(detail);
    match status {
        Some(status) => failure.with_status(status),
        None => failure,
    }
}
