use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;

use super::{
    PreparedApplyPatch, PreparedWritableLeaf, QuestionCallback, ToolOutputEmitter, ToolParallelism,
    ToolPermissionClass, ToolResult, background, bound_path, classify_tool, registry,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolOrigin {
    #[default]
    Builtin,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default = "default_tool_strict")]
    pub strict: bool,
    #[serde(skip)]
    pub origin: ToolOrigin,
}

fn default_tool_strict() -> bool {
    true
}

#[async_trait]
pub trait ToolHandler: Send + Sync {
    fn name(&self) -> &str;

    fn description(&self) -> &str;

    fn parameters(&self) -> Value;

    fn strict(&self) -> bool {
        true
    }

    fn origin(&self) -> ToolOrigin {
        ToolOrigin::Builtin
    }

    fn permission_class(&self) -> ToolPermissionClass {
        classify_tool(self.name())
    }

    /// The provider's own claim that the tool does not modify its environment; unverified.
    fn declares_read_only(&self) -> bool {
        false
    }

    /// Execution is exclusive unless this concrete handler has been reviewed
    /// and explicitly opts in to overlapping calls.
    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Exclusive
    }

    async fn execute(&self, args: Value) -> Result<Value>;

    async fn execute_tool_result(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<ToolResult> {
        self.execute_with_context(args, context)
            .await
            .map(|data| ToolResult::ok(self.name(), data))
    }

    async fn execute_with_context(
        &self,
        args: Value,
        _context: ToolExecutionContext,
    ) -> Result<Value> {
        self.execute(args).await
    }

    async fn execute_streaming(
        &self,
        args: Value,
        context: ToolExecutionContext,
        _emit: ToolOutputEmitter<'_>,
    ) -> Result<ToolResult> {
        self.execute_tool_result(args, context).await
    }

    fn spec(&self) -> ToolSpec {
        let parameters = self.parameters();
        let strict = self.strict();
        if strict {
            let missing = strict_parameter_violations(&parameters).unwrap_or_default();
            debug_assert!(
                missing.is_empty(),
                "strict tool schema for '{}' is missing required entries for properties: {missing:?}",
                self.name()
            );
        }
        ToolSpec {
            name: self.name().to_string(),
            description: self.description().to_string(),
            parameters,
            strict,
            origin: self.origin(),
        }
    }
}

/// OpenAI structured/strict function tools reject schemas where `required` omits
/// any key from `properties` (optional fields must still be listed and allow null).
/// Returns `None` when the schema has no `properties` object (nothing to verify).
fn strict_parameter_violations(parameters: &Value) -> Option<Vec<String>> {
    let properties = parameters.get("properties").and_then(Value::as_object)?;
    let required = parameters
        .get("required")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    Some(
        properties
            .keys()
            .filter(|key| !required.contains(key.as_str()))
            .cloned()
            .collect(),
    )
}

#[cfg(test)]
fn assert_strict_tool_parameters(tool_name: &str, parameters: &Value) {
    let missing = strict_parameter_violations(parameters)
        .unwrap_or_else(|| panic!("{tool_name}: parameters.properties must be an object"));
    assert!(
        missing.is_empty(),
        "{tool_name}: strict schema required must include every properties key; missing {missing:?}"
    );
}

#[derive(Clone, Default)]
pub struct ToolExecutionContext {
    pub(crate) history_cursor: Option<crate::projection::context_history::HistoryCursor>,
    pub(super) history_query: Option<registry::HistoryQuery>,
    pub allow_outside_workspace: bool,
    pub(crate) allow_patch_excerpt: bool,
    pub(crate) allow_tool_result_images: bool,
    pub(crate) allow_tool_result_pdf: bool,
    pub(crate) shell_tasks: Option<Arc<dyn background::ToolShellTasks>>,
    pub(crate) sleep_wake: Option<tokio::sync::watch::Receiver<bool>>,
    pub session_id: Option<String>,
    pub question_handler: Option<QuestionCallback>,
    pub(super) bound_path: Option<bound_path::BoundPath>,
    pub(super) prepared_writable_leaf: Option<PreparedWritableLeaf>,
    pub(super) prepared_apply_patch: Option<PreparedApplyPatch>,
}

impl std::fmt::Debug for ToolExecutionContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolExecutionContext")
            .field("allow_outside_workspace", &self.allow_outside_workspace)
            .field("allow_tool_result_images", &self.allow_tool_result_images)
            .field("allow_tool_result_pdf", &self.allow_tool_result_pdf)
            .field(
                "question_handler",
                &self.question_handler.as_ref().map(|_| "<question_handler>"),
            )
            .field(
                "prepared_writable_leaf",
                &self
                    .prepared_writable_leaf
                    .as_ref()
                    .map(|_| "<prepared_writable_leaf>"),
            )
            .field(
                "prepared_apply_patch",
                &self
                    .prepared_apply_patch
                    .as_ref()
                    .map(|_| "<prepared_apply_patch>"),
            )
            .finish()
    }
}

impl ToolExecutionContext {
    pub fn outside_workspace_granted() -> Self {
        Self {
            allow_outside_workspace: true,
            allow_patch_excerpt: false,
            allow_tool_result_images: false,
            allow_tool_result_pdf: false,
            shell_tasks: None,
            sleep_wake: None,
            history_cursor: None,
            history_query: None,
            session_id: None,
            question_handler: None,
            bound_path: None,
            prepared_writable_leaf: None,
            prepared_apply_patch: None,
        }
    }

    pub(super) fn attach_prepared_writable_leaf(&mut self, prepared: PreparedWritableLeaf) {
        self.prepared_writable_leaf = Some(prepared);
    }

    pub(super) fn attach_prepared_apply_patch(&mut self, prepared: PreparedApplyPatch) {
        self.prepared_apply_patch = Some(prepared);
    }

    pub(super) fn prepared_apply_patch(&self) -> Option<&PreparedApplyPatch> {
        self.prepared_apply_patch.as_ref()
    }
}
