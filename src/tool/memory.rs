use anyhow::{Context, Result};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

use crate::guidance::memory::{MemoryEdit, MemoryFiles, MemoryScope};
use crate::tool::names;
use crate::tool::{ToolExecutionContext, ToolHandler, ToolParallelism, ToolRegistry};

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
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    find: String,
    replace: String,
    cite_session: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    workspace: PathBuf,
}

#[async_trait]
impl ToolHandler for MemoryEditTool {
    fn name(&self) -> &'static str {
        names::TOOL_MEMORY_EDIT
    }

    fn description(&self) -> &'static str {
        "Proactively maintain cross-session memory. Use scope=user across projects and scope=project for this project only. <user_memory> and <project_memory> are session-start snapshots; edits appear next session. Edits apply in order. A failed match or exceeding the final character limit rejects the whole batch. Set `cite_session` on each edit. For a preference or decision learned here, set it to true. The tool automatically appends the current session ID in brackets to the new text to identify its source. Use false for routine edits. To find the original discussion, pass the ID from that citation without the brackets to `context__search` as `session_id`."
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
                            "find": {"type": "string", "description": "Exact text matching once in the current file, or empty to append"},
                            "replace": {"type": "string", "description": "New text, or empty to delete. Copy any citations in `find` that you want to keep."},
                            "cite_session": {"type": "boolean", "description": "Whether to cite the current session automatically. Ignored for deletions."}
                        },
                        "required": ["find", "replace", "cite_session"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["scope", "edits"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        self.execute_with_context(args, ToolExecutionContext::default())
            .await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        let args: EditArgs = serde_json::from_value(args)?;
        let mut edits = Vec::with_capacity(args.edits.len());
        let mut citation = None;
        for edit in args.edits {
            let mut replace = edit.replace;
            if edit.cite_session && !replace.is_empty() {
                let id = context
                    .session_id
                    .as_deref()
                    .context("cite_session requires an active session")?;
                let source = citation.get_or_insert_with(|| format!("[{id}]"));
                replace.push(' ');
                replace.push_str(source);
            }
            edits.push(MemoryEdit {
                find: edit.find,
                replace,
            });
        }
        let files = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || {
            let chars = files.edit(args.scope, &edits)?;
            let mut result = json!({
                "scope": args.scope,
                "chars": chars,
                "limit": files.limit(args.scope),
            });
            if let Some(citation) = citation {
                result["citation"] = citation.into();
            }
            Ok(result)
        })
        .await?
    }
}

#[async_trait]
impl ToolHandler for MemoryReadTool {
    fn name(&self) -> &'static str {
        names::TOOL_MEMORY_READ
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
