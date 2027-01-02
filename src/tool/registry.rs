use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tracing::{debug, warn};

use super::prepare::ToolTarget;
use super::{
    PreparedToolCall, ToolExecutionContext, ToolHandler, ToolOutputEmitter, ToolOutputStream,
    ToolParallelism, ToolPermissionClass, ToolResult, ToolScope, ToolSubagentCall, apply_patch,
    classify_tool, clock, code_analysis, command, config_validate, context_history, echo, fs, git,
    question, search, tool_class, web_fetch, web_search, workflow,
};
use super::{ToolOrigin, ToolSpec};
use crate::projection::context_history::{HistoryCursor, HistorySearchEntry};
use crate::workspace::Workspace;
use futures_util::future::BoxFuture;

pub(super) type HistoryQuery =
    Arc<dyn Fn(&HistoryCursor) -> Result<Vec<HistorySearchEntry>> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct ToolSessionStorage {
    pub sessions_dir: Arc<Path>,
    pub history: HistoryQuery,
}

pub(super) type Handlers = BTreeMap<String, Arc<dyn ToolHandler>>;

#[derive(Clone)]
pub struct ToolRegistry {
    workspace: Arc<Workspace>,
    storage: Option<ToolSessionStorage>,
    tools: Handlers,
    mcp: Option<tokio::sync::watch::Receiver<Handlers>>,
    parallelism_overrides: BTreeMap<String, ToolParallelism>,
    scope: ToolScope,
}

pub(super) fn insert_handler(
    tools: &mut Handlers,
    overrides: &BTreeMap<String, ToolParallelism>,
    tool: Arc<dyn ToolHandler>,
) -> Result<()> {
    let name = tool.name().to_string();
    if tools.contains_key(&name) {
        bail!("tool '{name}' is already registered");
    }
    if overrides.get(&name) == Some(&ToolParallelism::Parallel)
        && tool.parallelism() != ToolParallelism::Parallel
    {
        bail!("tool '{name}' does not declare parallel execution support");
    }
    tools.insert(name, tool);
    Ok(())
}

#[cfg(test)]
pub(super) fn test_workspace() -> Arc<Workspace> {
    Arc::new(Workspace::open(".").unwrap())
}

impl ToolRegistry {
    #[cfg(test)]
    pub fn default_tools() -> Self {
        Self::for_workspace(test_workspace())
    }

    pub(crate) fn for_workspace(workspace: Arc<Workspace>) -> Self {
        let mut registry = Self::empty(workspace);
        echo::register(&mut registry);
        clock::register(&mut registry);
        question::register(&mut registry);
        workflow::register(&mut registry);
        context_history::register(&mut registry);
        config_validate::register(&mut registry);
        fs::register(&mut registry);
        command::register(&mut registry);
        search::register(&mut registry);
        web_fetch::register(&mut registry);
        web_search::register(&mut registry);
        git::register(&mut registry);
        apply_patch::register(&mut registry);
        code_analysis::register(&mut registry);
        debug_assert!(
            registry
                .specs()
                .iter()
                .all(|spec| tool_class(&spec.name).is_some()),
            "a built-in tool is missing a ToolClass entry"
        );
        registry
    }

    #[cfg(test)]
    pub fn new() -> Self {
        Self::empty(test_workspace())
    }

    pub(crate) fn empty(workspace: Arc<Workspace>) -> Self {
        Self {
            workspace,
            storage: None,
            tools: BTreeMap::new(),
            mcp: None,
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
            mcp: self.mcp.clone(),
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

    pub(crate) fn bind_mcp(&mut self) -> super::ToolMcpCatalog {
        let (catalog, receiver) = super::ToolMcpCatalog::new();
        self.tools
            .retain(|_, tool| tool.origin() != ToolOrigin::Mcp);
        self.mcp = Some(receiver);
        catalog
    }

    pub(crate) fn refresh_mcp(&mut self) -> bool {
        let Some(receiver) = &mut self.mcp else {
            return false;
        };
        if !matches!(receiver.has_changed(), Ok(true)) {
            return false;
        }
        let current = receiver.borrow_and_update();
        self.tools
            .retain(|_, tool| tool.origin() != ToolOrigin::Mcp);
        self.tools.extend(
            current
                .iter()
                .map(|(name, tool)| (name.clone(), tool.clone())),
        );
        true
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
        insert_handler(&mut self.tools, &self.parallelism_overrides, Arc::new(tool))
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

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub(super) fn handler(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        self.tools.get(name).cloned()
    }

    pub(crate) fn dispatch(
        &self,
        prepared: PreparedToolCall,
        context: ToolExecutionContext,
        launch: impl FnOnce(ToolSubagentCall) -> BoxFuture<'static, Result<ToolResult>>,
    ) -> ToolExecution {
        let (target, args, context) = prepared.into_execution(context);
        match target {
            ToolTarget::Handler(tool) => self.registered(tool, args, context),
            ToolTarget::Subagent { name, request } => {
                let execution = request.map(launch);
                ToolExecution::Subagent(Box::pin(async move {
                    let result = match execution {
                        Ok(task) => task.await,
                        Err(error) => Err(error),
                    };
                    result.unwrap_or_else(|error| ToolResult::err(name, error.to_string()))
                }))
            }
        }
    }

    fn registered(
        &self,
        tool: Arc<dyn ToolHandler>,
        args: Value,
        mut context: ToolExecutionContext,
    ) -> ToolExecution {
        context.history_query = self
            .storage
            .as_ref()
            .map(|storage| Arc::clone(&storage.history));
        ToolExecution::Registered {
            tool,
            args,
            context,
            sessions_dir: self
                .storage
                .as_ref()
                .map(|storage| Arc::clone(&storage.sessions_dir)),
        }
    }

    #[cfg(test)]
    pub async fn call(&self, name: &str, args: Value) -> ToolResult {
        self.call_with_context(name, args, ToolExecutionContext::default())
            .await
    }

    #[cfg(test)]
    pub async fn call_with_context(
        &self,
        name: &str,
        args: Value,
        context: ToolExecutionContext,
    ) -> ToolResult {
        let mut emit = |_stream: ToolOutputStream, _chunk: String| Ok(());
        self.call_streaming(name, args, context, &mut emit).await
    }

    #[cfg(test)]
    pub async fn call_streaming(
        &self,
        name: &str,
        args: Value,
        context: ToolExecutionContext,
        emit: ToolOutputEmitter<'_>,
    ) -> ToolResult {
        if !self.allows(name) {
            warn!(tool_name = %name, scope = %self.scope, "tool rejected by scope");
            return ToolResult::err(name, self.scope.rejection_message(name));
        }

        let Some(tool) = self.tools.get(name) else {
            warn!(tool_name = %name, "unknown tool requested");
            return ToolResult::err(name, format!("unknown tool: {name}"));
        };

        self.registered(Arc::clone(tool), args, context)
            .run_streaming(emit)
            .await
    }
}

pub(crate) enum ToolExecution {
    Registered {
        tool: Arc<dyn ToolHandler>,
        args: Value,
        context: ToolExecutionContext,
        sessions_dir: Option<Arc<Path>>,
    },
    Subagent(BoxFuture<'static, ToolResult>),
}

impl ToolExecution {
    pub(crate) async fn run(self) -> ToolResult {
        let mut emit = |_stream: ToolOutputStream, _chunk: String| Ok(());
        self.run_streaming(&mut emit).await
    }

    pub(crate) async fn run_streaming(self, emit: ToolOutputEmitter<'_>) -> ToolResult {
        let (tool, args, context, sessions_dir) = match self {
            Self::Subagent(task) => return task.await,
            Self::Registered {
                tool,
                args,
                context,
                sessions_dir,
            } => (tool, args, context, sessions_dir),
        };
        let name = tool.name();
        debug!(tool_name = %name, args = %args, "calling tool");
        let history_cursor = context.history_cursor.clone();
        match tool.execute_streaming(args, context, emit).await {
            Ok(mut output) => {
                if let Some(cursor) = history_cursor
                    && let Err(error) = super::fold_artifact::retain_session_outputs(
                        name,
                        &mut output,
                        &cursor.session_id,
                        sessions_dir.as_deref(),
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
#[path = "../../tests/internal/tool/registry/registry_tests.rs"]
mod tests;
