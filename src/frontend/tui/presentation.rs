use crate::agent::is_subagent_tool_name;
use std::borrow::Cow;

pub(crate) fn provider_display_name(key: &str) -> Cow<'_, str> {
    match key {
        "chatgpt" => Cow::Borrowed("ChatGPT"),
        _ if key
            .strip_prefix("chatgpt-")
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n >= 2)) =>
        {
            Cow::Owned(key.replacen("chatgpt", "ChatGPT", 1))
        }
        _ => Cow::Borrowed(key),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPresentation {
    Hidden,
    Inline,
    CompactCard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPresentationStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
}

/// Render-facing context for TUI timeline tool items.
///
/// The TUI currently stores tool arguments/output as already-formatted text in the
/// timeline view models (not structured JSON). This context lets PresentationPolicy
/// own the single source of truth for whether a tool should be shown and how much
/// detail is reasonable by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolTextPresentationContext {
    pub name: String,
    pub status: ToolPresentationStatus,
    pub arguments: Option<String>,
    pub output: Option<String>,
}

impl ToolTextPresentationContext {
    pub fn new(name: impl Into<String>, status: ToolPresentationStatus) -> Self {
        Self {
            name: name.into(),
            status,
            arguments: None,
            output: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PresentationPolicy;

impl PresentationPolicy {
    pub fn tool_presentation_text(
        &self,
        context: &ToolTextPresentationContext,
    ) -> ToolPresentation {
        tool_presentation_impl(
            &context.name,
            context.status,
            is_quiet_success_text(context.output.as_deref()),
        )
    }
}

fn tool_presentation_impl(
    tool_name: &str,
    status: ToolPresentationStatus,
    is_quiet_success: bool,
) -> ToolPresentation {
    use crate::tool::ToolPermissionClass;

    // A completed user question is part of the conversation's durable decision trail.
    // It must remain visible even when a generic low-risk tool result would be quiet.
    if tool_name == crate::tool::names::TOOL_QUESTION {
        return ToolPresentation::CompactCard;
    }

    if tool_name == crate::tool::names::TOOL_WORKFLOW_TODOS {
        return ToolPresentation::CompactCard;
    }

    let class = crate::tool::classify_tool(tool_name);

    if is_subagent_tool_name(tool_name)
        || matches!(
            tool_name,
            crate::tool::names::TOOL_AGENT_SEND
                | crate::tool::names::TOOL_AGENT_WAIT
                | crate::tool::names::TOOL_PEER_SEND
                | crate::tool::names::TOOL_PEER_DISCOVER
        )
    {
        return ToolPresentation::CompactCard;
    }

    match status {
        ToolPresentationStatus::Pending => ToolPresentation::CompactCard,
        ToolPresentationStatus::Running => match class {
            ToolPermissionClass::Read | ToolPermissionClass::Preview => ToolPresentation::Inline,
            ToolPermissionClass::Write
            | ToolPermissionClass::Command
            | ToolPermissionClass::Unknown => ToolPresentation::CompactCard,
        },
        ToolPresentationStatus::Succeeded => {
            // Safety/audit trail: never hide write/command/unknown tool executions.
            // Quiet success hiding is only allowed for low-risk read/preview tools.
            if is_quiet_success {
                match class {
                    ToolPermissionClass::Read | ToolPermissionClass::Preview => {
                        ToolPresentation::Hidden
                    }
                    ToolPermissionClass::Write
                    | ToolPermissionClass::Command
                    | ToolPermissionClass::Unknown => ToolPresentation::CompactCard,
                }
            } else {
                match class {
                    ToolPermissionClass::Read | ToolPermissionClass::Preview => {
                        ToolPresentation::Inline
                    }
                    ToolPermissionClass::Write
                    | ToolPermissionClass::Command
                    | ToolPermissionClass::Unknown => ToolPresentation::CompactCard,
                }
            }
        }
        ToolPresentationStatus::Failed => ToolPresentation::CompactCard,
    }
}

fn is_quiet_success_text(output: Option<&str>) -> bool {
    let Some(output) = output else {
        return true;
    };
    output.trim().is_empty()
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/presentation/presentation_tests.rs"]
mod tests;
