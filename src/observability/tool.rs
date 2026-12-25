use crate::event_store::ToolResult;
use crate::permission::ToolEffectKind;
use std::time::Duration;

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
    pub args_json_bytes: usize,
    pub duration: Option<Duration>,
    pub permission_class: crate::permission::ToolPermissionClass,
    pub status: ToolExecutionStatus,
    pub rejection: Option<ToolExecutionRejection>,
    pub output: ToolResult,
    pub history_output: Option<ToolResult>,
    pub effects: ToolEffects,
}

impl ToolExecutionStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Executed => "executed",
            Self::Rejected => "rejected",
            Self::TimedOut => "timed_out",
        }
    }
}

impl ToolExecutionRejection {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::InvalidJsonArguments => "invalid_json_arguments",
            Self::ToolScopeDenied => "tool_scope_denied",
            Self::DelegationScopeDenied => "delegation_scope_denied",
            Self::ReturnedToRequester => "returned_to_requester",
            Self::PermissionDeniedByPolicy => "permission_denied_by_policy",
            Self::PermissionDeniedByUser => "permission_denied_by_user",
        }
    }
}

impl ToolExecutionRecord {
    pub(crate) fn with_duration(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    pub(crate) fn log(&self, turn_id: u64) {
        tracing::debug!(
            turn_id,
            call_id = %self.call_id,
            tool_name = %self.tool_name,
            args_json_bytes = self.args_json_bytes,
            permission_class = self.permission_class.as_str(),
            status = self.status.as_str(),
            rejection = self.rejection.map(ToolExecutionRejection::as_str),
            output_ok = self.output.ok,
            duration_ms = self.duration.map(|duration| duration.as_millis() as u64),
            "tool execution"
        );
    }
}
