use anyhow::Result;
use serde_json::json;
#[cfg(test)]
use serde_json::{Map, Value};
use tracing::{Span, field};

use crate::permission::ToolEffectKind;
use crate::transcript::ToolResult;
pub const TARGET: &str = "letcode::langfuse";

/// The cache-specific Langfuse metadata for one request iteration.  This
/// deliberately contains only scalar telemetry, never prompt material.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CacheMetadataProjection {
    pub configured: bool,
    pub hint_serialized: bool,
    pub retention_sent: Option<String>,
    pub stable_prefix_segments: u64,
    pub first_volatile_index: Option<u64>,
    pub stable_prompt_tokens: u64,
    pub volatile_prompt_tokens: u64,
    pub cacheable_prefix_tokens: u64,
    pub stable_after_boundary_tokens: u64,
    pub local_prefix_fingerprint: Option<String>,
    pub routing_key: Option<String>,
    pub actual_cached_tokens: Option<u64>,
}

#[cfg(test)]
pub(crate) fn cache_metadata_projection(
    cache: &CacheUsageReport,
    first_volatile_index: Option<usize>,
) -> CacheMetadataProjection {
    CacheMetadataProjection {
        configured: cache.configured,
        hint_serialized: cache.hint_serialized,
        retention_sent: cache
            .retention_sent
            .map(|retention| format!("{retention:?}")),
        stable_prefix_segments: as_u64(cache.stable_prefix_segments),
        first_volatile_index: first_volatile_index.map(as_u64),
        stable_prompt_tokens: cache.stable_prompt_tokens,
        volatile_prompt_tokens: cache.volatile_prompt_tokens,
        cacheable_prefix_tokens: cache.cacheable_prefix_tokens,
        stable_after_boundary_tokens: cache.stable_after_boundary_tokens,
        local_prefix_fingerprint: cache
            .local_prefix_fingerprint
            .as_deref()
            .map(bounded_metadata_string),
        routing_key: cache.routing_key.as_deref().map(bounded_metadata_string),
        actual_cached_tokens: cache.actual_cached_tokens,
    }
}

#[cfg(test)]
fn bounded_metadata_string(value: &str) -> String {
    value.chars().take(128).collect()
}

#[cfg(test)]
impl CacheMetadataProjection {
    fn values(&self) -> Map<String, Value> {
        let mut values = Map::new();
        values.insert("configured".into(), Value::Bool(self.configured));
        values.insert("hint_serialized".into(), Value::Bool(self.hint_serialized));
        values.insert(
            "stable_prefix_segments".into(),
            self.stable_prefix_segments.into(),
        );
        values.insert(
            "stable_prompt_tokens".into(),
            self.stable_prompt_tokens.into(),
        );
        values.insert(
            "volatile_prompt_tokens".into(),
            self.volatile_prompt_tokens.into(),
        );
        values.insert(
            "cacheable_prefix_tokens".into(),
            self.cacheable_prefix_tokens.into(),
        );
        values.insert(
            "stable_after_boundary_tokens".into(),
            self.stable_after_boundary_tokens.into(),
        );
        for (name, value) in [
            ("retention_sent", self.retention_sent.as_ref()),
            (
                "local_prefix_fingerprint",
                self.local_prefix_fingerprint.as_ref(),
            ),
            ("routing_key", self.routing_key.as_ref()),
        ] {
            if let Some(value) = value {
                values.insert(name.into(), Value::String(value.clone()));
            }
        }
        for (name, value) in [
            ("first_volatile_index", self.first_volatile_index),
            ("actual_cached_tokens", self.actual_cached_tokens),
        ] {
            if let Some(value) = value {
                values.insert(name.into(), value.into());
            }
        }
        values
    }
}

pub fn tool_span(turn_id: u64, tool_name: &str, call_id: &str, args_json_len: usize) -> Span {
    tracing::info_span!(
        target: TARGET,
        "tool.call",
        "otel.name" = %format!("tool {tool_name}"),
        "otel.kind" = "internal",
        "langfuse.observation.type" = "tool",
        "langfuse.observation.input" = %safe_tool_input_json(tool_name, args_json_len),
        "langfuse.observation.output" = field::Empty,
        "langfuse.observation.metadata.tool_name" = %tool_name,
        "langfuse.observation.metadata.call_id" = %call_id,
        "langfuse.observation.metadata.args_json_bytes" = as_u64(args_json_len),
        "langfuse.observation.metadata.permission_class" = field::Empty,
        "langfuse.observation.metadata.execution_status" = field::Empty,
        "langfuse.observation.metadata.execution_rejection" = field::Empty,
        "langfuse.observation.metadata.effect_kind" = field::Empty,
        "langfuse.observation.metadata.output_ok" = field::Empty,
        "langfuse.observation.metadata.output_has_data" = field::Empty,
        "langfuse.observation.metadata.error_recoverable" = field::Empty,
        "langfuse.observation.metadata.error_message_chars" = field::Empty,
        "letcode.turn.id" = turn_id,
        "tool.name" = %tool_name,
        "tool.call_id" = %call_id,
        "tool.args_json.bytes" = as_u64(args_json_len),
        "tool.permission_class" = field::Empty,
        "tool.execution.status" = field::Empty,
        "tool.execution.rejection" = field::Empty,
        "tool.effect.kind" = field::Empty,
        "tool.output.ok" = field::Empty,
        "tool.output.has_data" = field::Empty,
        "tool.error.recoverable" = field::Empty,
        "tool.error.message.chars" = field::Empty,
        "otel.status_code" = field::Empty,
        "otel.status_description" = field::Empty,
        "error.type" = field::Empty,
    )
}

pub fn finish_tool_span(span: &Span, result: &Result<ToolExecutionRecord>) {
    match result {
        Ok(record) => {
            let effect_kind = tool_effect_kind_label(record.effects.kind);
            let error_recoverable = record.output.error.as_ref().map(|error| error.recoverable);
            let error_message_chars = record
                .output
                .error
                .as_ref()
                .map(|error| error.message.chars().count())
                .unwrap_or(0);

            span.record("tool.permission_class", record.permission_class.as_str());
            span.record("tool.execution.status", record.status.as_str());
            span.record("tool.effect.kind", effect_kind);
            span.record(
                "langfuse.observation.metadata.permission_class",
                record.permission_class.as_str(),
            );
            span.record(
                "langfuse.observation.metadata.execution_status",
                record.status.as_str(),
            );
            span.record("langfuse.observation.metadata.effect_kind", effect_kind);
            if let Some(rejection) = record.rejection {
                span.record("tool.execution.rejection", rejection.as_str());
                span.record(
                    "langfuse.observation.metadata.execution_rejection",
                    rejection.as_str(),
                );
            }
            span.record("tool.output.ok", record.output.ok);
            span.record("tool.output.has_data", record.output.data.is_some());
            span.record("langfuse.observation.metadata.output_ok", record.output.ok);
            span.record(
                "langfuse.observation.metadata.output_has_data",
                record.output.data.is_some(),
            );
            if let Some(error) = &record.output.error {
                span.record("tool.error.recoverable", error.recoverable);
                span.record(
                    "langfuse.observation.metadata.error_recoverable",
                    error.recoverable,
                );
            }
            span.record("tool.error.message.chars", as_u64(error_message_chars));
            span.record(
                "langfuse.observation.metadata.error_message_chars",
                as_u64(error_message_chars),
            );

            let safe_output = safe_tool_output_json(
                record.status.as_str(),
                record.rejection.map(|rejection| rejection.as_str()),
                effect_kind,
                record.output.ok,
                record.output.data.is_some(),
                error_recoverable,
                error_message_chars,
            );
            span.record("langfuse.observation.output", safe_output.as_str());

            if let Some(error_type) = tool_span_error_type(record.status, record.output.ok) {
                record_error(span, error_type);
            } else {
                record_ok(span);
            }
        }
        Err(_) => {
            let safe_output = json!({ "status": "error" }).to_string();
            span.record("langfuse.observation.output", safe_output.as_str());
            record_error(span, "tool_execution_error");
        }
    }
}

fn tool_span_error_type(status: ToolExecutionStatus, output_ok: bool) -> Option<&'static str> {
    match status {
        ToolExecutionStatus::Executed if !output_ok => Some("tool_output_error"),
        ToolExecutionStatus::TimedOut => Some("tool_timed_out"),
        ToolExecutionStatus::Executed | ToolExecutionStatus::Rejected => None,
    }
}

fn record_ok(span: &Span) {
    span.record("otel.status_code", "Ok");
}

fn record_error(span: &Span, error_type: &'static str) {
    span.record("otel.status_code", "Error");
    span.record("otel.status_description", error_type);
    span.record("error.type", error_type);
}

fn safe_tool_input_json(tool_name: &str, args_json_len: usize) -> String {
    json!({
        "tool_name": tool_name,
        "args_json_bytes": as_u64(args_json_len),
    })
    .to_string()
}

fn safe_tool_output_json(
    status: &'static str,
    rejection: Option<&'static str>,
    effect_kind: &'static str,
    output_ok: bool,
    output_has_data: bool,
    error_recoverable: Option<bool>,
    error_message_chars: usize,
) -> String {
    json!({
        "status": status,
        "rejection": rejection,
        "effect_kind": effect_kind,
        "output_ok": output_ok,
        "output_has_data": output_has_data,
        "error_recoverable": error_recoverable,
        "error_message_chars": as_u64(error_message_chars),
    })
    .to_string()
}

fn tool_effect_kind_label(kind: ToolEffectKind) -> &'static str {
    match kind {
        ToolEffectKind::Read => "read",
        ToolEffectKind::Write => "write",
        ToolEffectKind::Command => "command",
        ToolEffectKind::Validation => "validation",
        ToolEffectKind::WorkflowControl => "workflow_control",
        ToolEffectKind::Diagnostic => "diagnostic",
        ToolEffectKind::Unknown => "unknown",
    }
}

fn as_u64(value: usize) -> u64 {
    value.try_into().unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "../tests/internal/langfuse_trace/tests.rs"]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolExecutionStatus {
    Executed,
    Rejected,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolExecutionRejection {
    InvalidJsonArguments,
    ToolScopeDenied,
    DelegationScopeDenied,
    /// The auto-reviewer asked the requester to explain the call, so it was
    /// handed back instead of being decided.
    ReturnedToRequester,
    PermissionDeniedByPolicy,
    PermissionDeniedByUser,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolEffects {
    pub kind: ToolEffectKind,
    pub primary_path: Option<String>,
    pub edited_paths: Vec<String>,
    pub command: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolExecutionRecord {
    pub call_id: String,
    pub tool_name: String,
    #[allow(dead_code)]
    pub permission_class: crate::permission::ToolPermissionClass,
    #[allow(dead_code)]
    pub status: ToolExecutionStatus,
    #[allow(dead_code)]
    pub rejection: Option<ToolExecutionRejection>,
    pub output: ToolResult,
    pub history_output: Option<ToolResult>,
    pub effects: ToolEffects,
}

/// Cache telemetry for the exact request represented by a token-usage event.
/// Configuration and serialized hints describe request intent; only
/// `actual_cached_tokens` describes a provider-reported cache hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheUsageReport {
    pub configured: bool,
    pub hint_serialized: bool,
    pub retention_sent: Option<crate::config::PromptCacheRetention>,
    pub stable_prefix_segments: usize,
    pub stable_prompt_tokens: u64,
    pub volatile_prompt_tokens: u64,
    pub cacheable_prefix_tokens: u64,
    pub stable_after_boundary_tokens: u64,
    pub local_prefix_fingerprint: Option<String>,
    pub routing_key: Option<String>,
    pub actual_cached_tokens: Option<u64>,
}
