use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tracing::{debug, warn};

use super::{
    ToolExecutionContext, ToolHandler, ToolOutputEmitter, ToolOutputStream, ToolParallelism,
    ToolResult,
};
use crate::context_history::{HistoryCursor, HistorySearchEntry};
use crate::permission::{ToolPermissionClass, ToolScope, classify_tool};
use crate::request_builder::ToolSpec;
use crate::workspace::Workspace;

pub(super) type HistoryQuery =
    Arc<dyn Fn(&HistoryCursor) -> Result<Vec<HistorySearchEntry>> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct ToolSessionStorage {
    pub sessions_dir: Arc<Path>,
    pub history: HistoryQuery,
}

#[derive(Clone)]
pub struct ToolRegistry {
    workspace: Arc<Workspace>,
    storage: Option<ToolSessionStorage>,
    tools: BTreeMap<String, Arc<dyn ToolHandler>>,
    parallelism_overrides: BTreeMap<String, ToolParallelism>,
    scope: ToolScope,
}

impl ToolRegistry {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::empty(super::test_workspace())
    }

    pub(crate) fn empty(workspace: Arc<Workspace>) -> Self {
        Self {
            workspace,
            storage: None,
            tools: BTreeMap::new(),
            parallelism_overrides: BTreeMap::new(),
            scope: ToolScope::default(),
        }
    }

    pub(crate) fn workspace(&self) -> &Arc<Workspace> {
        &self.workspace
    }

    pub(crate) fn bind_session_storage(&mut self, storage: ToolSessionStorage) {
        self.storage = Some(storage);
    }

    fn sessions_dir(&self) -> Option<&Path> {
        self.storage
            .as_ref()
            .map(|storage| storage.sessions_dir.as_ref())
    }

    pub(crate) fn is_trusted_artifact_path(&self, path: &Path) -> bool {
        super::fold_artifact::is_trusted_artifact_path(path, self.sessions_dir())
    }

    pub fn register<T>(&mut self, tool: T)
    where
        T: ToolHandler + 'static,
    {
        let name = tool.name().to_string();
        assert!(
            self.parallelism_overrides.get(&name) != Some(&ToolParallelism::Parallel)
                || tool.parallelism() == ToolParallelism::Parallel,
            "tool '{name}' does not declare parallel execution support"
        );
        self.tools.insert(name, Arc::new(tool));
    }

    pub fn scoped(&self, scope: ToolScope) -> Self {
        Self {
            workspace: Arc::clone(&self.workspace),
            storage: self.storage.clone(),
            tools: self.tools.clone(),
            parallelism_overrides: self.parallelism_overrides.clone(),
            scope,
        }
    }

    pub fn without_tools(mut self, names: &[&str]) -> Self {
        for name in names {
            self.tools.remove(*name);
        }
        self
    }

    /// Remove a dynamically registered tool. Returns whether it was present.
    pub fn remove(&mut self, name: &str) -> bool {
        self.tools.remove(name).is_some()
    }

    pub fn scope(&self) -> ToolScope {
        self.scope
    }

    pub fn allows(&self, name: &str) -> bool {
        self.scope.allows_tool(name)
            || (self.scope == ToolScope::ReadOnlyExplorer
                && self
                    .tools
                    .get(name)
                    .is_some_and(|tool| tool.declares_read_only()))
    }

    pub fn try_register<T>(&mut self, tool: T) -> Result<()>
    where
        T: ToolHandler + 'static,
    {
        let name = tool.name().to_string();
        if self.tools.contains_key(&name) {
            bail!("tool '{name}' is already registered");
        }
        if self.parallelism_overrides.get(&name) == Some(&ToolParallelism::Parallel)
            && tool.parallelism() != ToolParallelism::Parallel
        {
            bail!("tool '{name}' does not declare parallel execution support");
        }
        self.tools.insert(name, Arc::new(tool));
        Ok(())
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .values()
            .filter(|tool| self.allows(tool.name()))
            .map(|tool| tool.spec())
            .collect()
    }

    pub fn permission_class(&self, name: &str) -> ToolPermissionClass {
        self.tools
            .get(name)
            .map(|tool| tool.permission_class())
            .unwrap_or_else(|| classify_tool(name))
    }

    pub fn parallelism(&self, name: &str) -> ToolParallelism {
        let Some(tool) = self.tools.get(name) else {
            return ToolParallelism::Exclusive;
        };
        match self.parallelism_overrides.get(name).copied() {
            Some(ToolParallelism::Exclusive) => ToolParallelism::Exclusive,
            Some(ToolParallelism::Parallel) if tool.parallelism() == ToolParallelism::Parallel => {
                ToolParallelism::Parallel
            }
            _ => tool.parallelism(),
        }
    }

    pub fn set_parallelism_overrides(
        &mut self,
        overrides: impl IntoIterator<Item = (String, ToolParallelism)>,
    ) -> Result<()> {
        let overrides = overrides.into_iter().collect::<BTreeMap<_, _>>();
        for (name, mode) in &overrides {
            if *mode == ToolParallelism::Parallel
                && self
                    .tools
                    .get(name)
                    .is_some_and(|tool| tool.parallelism() != ToolParallelism::Parallel)
            {
                bail!("tool '{name}' does not declare parallel execution support");
            }
        }
        self.parallelism_overrides = overrides;
        Ok(())
    }

    pub(crate) fn parallelism_overrides(&self) -> &BTreeMap<String, ToolParallelism> {
        &self.parallelism_overrides
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    #[cfg(test)]
    pub async fn call(&self, name: &str, args: Value) -> ToolResult {
        self.call_with_context(name, args, ToolExecutionContext::default())
            .await
    }

    pub async fn call_with_context(
        &self,
        name: &str,
        args: Value,
        context: ToolExecutionContext,
    ) -> ToolResult {
        let mut emit = |_stream: ToolOutputStream, _chunk: String| Ok(());
        self.call_streaming(name, args, context, &mut emit).await
    }

    pub async fn call_streaming(
        &self,
        name: &str,
        args: Value,
        mut context: ToolExecutionContext,
        emit: ToolOutputEmitter<'_>,
    ) -> ToolResult {
        debug!(tool_name = %name, args = %args, "calling tool");

        if !self.allows(name) {
            warn!(tool_name = %name, scope = %self.scope, "tool rejected by scope");
            return ToolResult::err(name, self.scope.rejection_message(name));
        }

        let Some(tool) = self.tools.get(name) else {
            warn!(tool_name = %name, "unknown tool requested");
            return ToolResult::err(name, format!("unknown tool: {name}"));
        };

        let history_cursor = context.history_cursor.clone();
        context.history_query = self
            .storage
            .as_ref()
            .map(|storage| Arc::clone(&storage.history));
        match tool.execute_streaming(args, context, emit).await {
            Ok(mut output) => {
                if let Some(cursor) = history_cursor
                    && let Err(error) = super::fold_artifact::retain_session_outputs(
                        name,
                        &mut output,
                        &cursor.session_id,
                        self.sessions_dir(),
                    )
                    .await
                {
                    // Preserve the operation's observed result; report that its
                    // original output could not be retained instead of claiming success.
                    if let Some(data) = output.data.as_mut().and_then(Value::as_object_mut) {
                        data.insert("operation_ok".into(), Value::Bool(output.ok));
                    }
                    output.ok = false;
                    output.error = Some(super::ToolError {
                        message: format!("output retention failed: {error}"),
                        recoverable: true,
                    });
                }
                output
            }
            Err(err) => {
                warn!(tool_name = %name, error = %err, "tool execution failed");
                ToolResult::err(name, err.to_string())
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/tool/registry/tests.rs"]
mod tests;
