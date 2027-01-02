//! Single source of truth for each tool's static classification.
//!
//! Permission, explorer visibility, and effect kind are separate dimensions:
//! a read-only tool is not automatically visible to the read-only explorer, and
//! an effect kind is not a permission class. They are declared together here so
//! consumers do not maintain parallel name lists.

use crate::tool::names;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPermissionClass {
    Read,
    Preview,
    Write,
    Command,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolScope {
    #[default]
    FullAccess,
    ReadOnlyExplorer,
}

impl ToolScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FullAccess => "full_access",
            Self::ReadOnlyExplorer => "read_only_explorer",
        }
    }

    pub fn allows_tool(self, tool: &str) -> bool {
        match self {
            Self::FullAccess => true,
            Self::ReadOnlyExplorer => is_read_only_explorer_tool(tool),
        }
    }

    pub fn rejection_message(self, tool: &str) -> String {
        format!("tool '{tool}' is not allowed in {} scope", self.as_str())
    }
}

fn is_read_only_explorer_tool(tool: &str) -> bool {
    tool_class(tool).is_some_and(|class| class.explorer_allowed)
}

impl std::fmt::Display for ToolScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ToolPermissionClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Preview => "preview",
            Self::Write => "write",
            Self::Command => "command",
            Self::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for ToolPermissionClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

pub fn classify_tool(tool: &str) -> ToolPermissionClass {
    tool_class(tool)
        .map(|class| class.permission)
        .unwrap_or(ToolPermissionClass::Unknown)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolEffectKind {
    Read,
    Write,
    Command,
    Validation,
    WorkflowControl,
    Diagnostic,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToolClass {
    pub permission: ToolPermissionClass,
    pub explorer_allowed: bool,
    pub effect: ToolEffectKind,
}

pub(crate) fn tool_class(name: &str) -> Option<ToolClass> {
    use ToolEffectKind as Effect;
    use ToolPermissionClass as Permission;

    let spec = match name {
        // Read-only results that the read-only explorer may run.
        names::TOOL_SKILL
        | names::TOOL_CLOCK_CURR_TIME
        | names::TOOL_FS_LIST
        | names::TOOL_FS_READ
        | names::TOOL_SEARCH_RG
        | names::TOOL_WEB_FETCH
        | names::TOOL_WEB_SEARCH
        | names::TOOL_GIT
        | names::TOOL_CODE_AST_SEARCH => ToolClass {
            permission: Permission::Read,
            explorer_allowed: true,
            effect: Effect::Read,
        },
        // Read-only, explorer-allowed, but with no file or command effect.
        names::TOOL_UTIL_ECHO
        | names::TOOL_QUESTION
        | names::TOOL_SKILL_RESOURCE_LIST
        | names::TOOL_SKILL_RESOURCE_READ => ToolClass {
            permission: Permission::Read,
            explorer_allowed: true,
            effect: Effect::Unknown,
        },
        // Read-only but not exposed to the read-only explorer.
        names::TOOL_CONFIG_VALIDATE | names::TOOL_PEER_DISCOVER => ToolClass {
            permission: Permission::Read,
            explorer_allowed: false,
            effect: Effect::Unknown,
        },
        // Session-history retrieval is agent-facing and needs no approval.
        names::TOOL_CONTEXT_SEARCH | names::TOOL_CONTEXT_EXPAND | names::TOOL_MEMORY_READ => {
            ToolClass {
                permission: Permission::Read,
                explorer_allowed: false,
                effect: Effect::Read,
            }
        }
        // Preview commands that only read: AST diffs, read-only delegates, and
        // subagent control.
        names::TOOL_CODE_AST_REPLACE_PREVIEW
        | names::TOOL_AGENT_EXPLORE
        | names::TOOL_AGENT_ORACLE
        | names::TOOL_AGENT_DESIGNER
        | names::TOOL_AGENT_LIBRARIAN
        | names::TOOL_AGENT_JOBS
        | names::TOOL_AGENT_STATUS
        | names::TOOL_AGENT_WAIT
        | names::TOOL_AGENT_CANCEL
        | names::TOOL_AGENT_SEND => ToolClass {
            permission: Permission::Preview,
            explorer_allowed: false,
            effect: Effect::Read,
        },
        names::TOOL_WORKFLOW_TODOS | names::TOOL_WORKFLOW_SLEEP => ToolClass {
            permission: Permission::Preview,
            explorer_allowed: false,
            effect: Effect::WorkflowControl,
        },
        names::TOOL_PEER_SEND => ToolClass {
            permission: Permission::Preview,
            explorer_allowed: false,
            effect: Effect::Unknown,
        },
        names::TOOL_AGENT_FIXER
        | names::TOOL_AGENT_GENERAL
        | names::TOOL_FS_WRITE
        | names::TOOL_FS_APPEND
        | names::TOOL_FS_MKDIR
        | names::TOOL_EDIT_APPLY_PATCH
        | names::TOOL_MEMORY_EDIT => ToolClass {
            permission: Permission::Write,
            explorer_allowed: false,
            effect: Effect::Write,
        },
        names::TOOL_SHELL_EXEC => ToolClass {
            permission: Permission::Command,
            explorer_allowed: false,
            effect: Effect::Command,
        },
        names::TOOL_SHELL_OUTPUT | names::TOOL_SHELL_WAIT => ToolClass {
            permission: Permission::Read,
            explorer_allowed: false,
            effect: Effect::Read,
        },
        names::TOOL_SHELL_CANCEL => ToolClass {
            permission: Permission::Read,
            explorer_allowed: false,
            effect: Effect::Command,
        },
        _ => return None,
    };
    Some(spec)
}

#[cfg(test)]
#[path = "../../tests/internal/tool/classification/classification_tests.rs"]
mod tests;
