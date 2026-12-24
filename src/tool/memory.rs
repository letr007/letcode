use anyhow::Result;
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

use crate::guidance::memory::{MemoryEdit, MemoryFiles, MemoryScope};
use crate::tool::{ToolHandler, ToolParallelism, ToolRegistry};
use crate::tool_names;

struct MemoryEditTool(Arc<MemoryFiles>);
struct MemoryReadTool {
    files: Arc<MemoryFiles>,
    workspace: Arc<crate::workspace::Workspace>,
}

pub(crate) fn register(registry: &mut ToolRegistry, files: Arc<MemoryFiles>) {
    registry.register(MemoryEditTool(Arc::clone(&files)));
    registry.register(MemoryReadTool {
        files,
        workspace: Arc::clone(registry.workspace()),
    });
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditArgs {
    scope: MemoryScope,
    edits: Vec<MemoryEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    workspace: PathBuf,
}

#[async_trait]
impl ToolHandler for MemoryEditTool {
    fn name(&self) -> &'static str {
        tool_names::TOOL_MEMORY_EDIT
    }

    fn description(&self) -> &'static str {
        "Maintain your cross-session memory on your own initiative, without waiting to be asked. scope=user holds what applies across all projects; scope=project holds what applies only to this project. Their contents at session start are the <user_memory> and <project_memory> blocks; edits take effect from the next session. To keep a pointer to the source discussion, cite the session id from the <memory> block; `context__search` with that session_id finds it later. Each `find` must match the current file exactly once; an empty `find` appends `replace`. Edits apply in order and are rejected as a whole if the result exceeds the character limit."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "scope": {"type": "string", "enum": ["user", "project"]},
                "edits": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "properties": {
                            "find": {"type": "string", "description": "Exact current text to replace, or empty to append"},
                            "replace": {"type": "string", "description": "Replacement text; empty removes the matched text"}
                        },
                        "required": ["find", "replace"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["scope", "edits"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let args: EditArgs = serde_json::from_value(args)?;
        let files = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || {
            let chars = files.edit(args.scope, &args.edits)?;
            Ok(json!({
                "scope": args.scope,
                "chars": chars,
                "limit": files.limit(args.scope),
            }))
        })
        .await?
    }
}

#[async_trait]
impl ToolHandler for MemoryReadTool {
    fn name(&self) -> &'static str {
        tool_names::TOOL_MEMORY_READ
    }

    fn description(&self) -> &'static str {
        "Read another project's MEMORY.md by its workspace path. Worktrees of one repository share a memory. Use the project_memory block when available for the current project."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "workspace": {"type": "string", "description": "Absolute path of a directory inside the project"}
            },
            "required": ["workspace"],
            "additionalProperties": false
        })
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let args: ReadArgs = serde_json::from_value(args)?;
        let files = Arc::clone(&self.files);
        let workspace = self.workspace.root().join(args.workspace);
        tokio::task::spawn_blocking(move || {
            let memory = files.read_project(&workspace)?;
            let content = memory.content.unwrap_or_default();
            Ok(json!({
                "workspace": memory.identity,
                "exists": !content.is_empty(),
                "content": content,
                "chars": content.chars().count(),
            }))
        })
        .await?
    }
}

#[cfg(test)]
#[path = "../../tests/internal/tool/memory/memory_tests.rs"]
mod tests;
