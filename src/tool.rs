mod apply_patch;
mod args;
pub(crate) mod background;
mod bound_path;
mod classification;
mod clock;
mod code_analysis;
pub(crate) mod command;
mod config_validate;
mod context_history;
mod delegation;
mod fold_artifact;
pub(crate) mod format;
mod fs;
mod git;
pub(crate) mod mcp;
mod mcp_catalog;
pub(crate) mod names;
pub(crate) use mcp_catalog::ToolMcpCatalog;
mod echo;
mod handler;
pub(crate) mod memory;
mod output;
mod paths;
pub(crate) mod peer;
mod prepare;
pub(crate) mod process_tree;
mod question;
mod registry;
mod resource;
mod search;
pub(crate) mod skill;
pub(crate) mod subagent;
mod web_fetch;
mod web_search;
mod workflow;
mod writable_leaf;

pub use crate::configuration::ToolParallelism;
pub use crate::event_store::{ToolError, ToolResult};
pub(crate) use apply_patch::{PreparedApplyPatch, prepare_apply_patch_targets};
pub(crate) use classification::{ToolEffectKind, tool_class};
pub use classification::{ToolPermissionClass, ToolScope, classify_tool};
pub use delegation::NormalizedSubagentInput;
pub(crate) use delegation::{
    SubagentPathScope, delegation_scope_denial, is_delegation_path_scoped_tool,
    normalize_subagent_input, subagent_parameters_schema,
};
pub use handler::{ToolExecutionContext, ToolHandler, ToolOrigin, ToolSpec};
pub use output::{ToolOutputEmitter, ToolOutputStream};
pub(crate) use paths::canonical_subagent_observed_path;
pub(crate) use prepare::{PreparedToolCall, ToolPreparation, ToolPreparationError};
pub(crate) use question::validate_question_answers;
pub use question::{
    QuestionCallback, QuestionOption, QuestionRequest, QuestionResponse, QuestionSpec,
};
pub use registry::ToolRegistry;
#[cfg(test)]
use registry::test_workspace;
pub(crate) use registry::{ToolExecution, ToolSessionStorage};
pub use resource::ExternalWorkspaceAccess;
pub(crate) use resource::PermissionResource;
use resource::{external_workspace_access_for_tool, permission_resource_for_tool};
pub(crate) use subagent::ToolSubagentCall;
pub use subagent::{SubagentInvocation, ToolSubagentControl};
use writable_leaf::{PreparedWritableLeaf, prepare_writable_leaf};

const DEFAULT_READ_LINE_LIMIT: usize = 200;
const MAX_READ_LINE_LIMIT: usize = 5_000;
const MAX_READ_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_READ_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
pub(crate) const MAX_READ_PDF_BYTES: u64 = 20 * 1024 * 1024;
const COMMAND_TIMEOUT_SECS: u64 = 300;
const MAX_SUBAGENT_TEXT_FIELD_CHARS: usize = 16_000;
const MAX_SUBAGENT_LIST_ITEMS: usize = 128;

#[cfg(test)]
#[path = "../tests/internal/tool/io_tests.rs"]
mod io_tests;

#[cfg(test)]
#[path = "../tests/internal/tool/tool_tests.rs"]
mod tests;
