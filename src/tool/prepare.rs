use super::bound_path::BoundPath;
use super::subagent::{is_subagent_control_tool_name, is_subagent_tool_name};
use super::{
    ExternalWorkspaceAccess, PermissionResource, PreparedApplyPatch, PreparedWritableLeaf,
    SubagentPathScope, ToolExecutionContext, ToolPermissionClass, ToolRegistry,
    delegation_scope_denial, external_workspace_access_for_tool, is_delegation_path_scoped_tool,
    permission_resource_for_tool, prepare_apply_patch_targets, prepare_writable_leaf,
};
use super::{ToolHandler, ToolSubagentCall, classify_tool};
use crate::configuration::SubagentMode;
use crate::tool_names;
use anyhow::Result;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub(super) enum ToolTarget {
    Handler(Arc<dyn ToolHandler>),
    Subagent {
        name: String,
        request: Result<ToolSubagentCall>,
    },
}

pub(crate) struct PreparedToolCall {
    pub args: Value,
    pub class: ToolPermissionClass,
    pub resource: Option<PermissionResource>,
    pub external: Option<ExternalWorkspaceAccess>,
    pub trusted_artifacts: bool,
    pub delegated: bool,
    target: ToolTarget,
    path: Option<BoundPath>,
    writable: Option<PreparedWritableLeaf>,
    patch: Option<PreparedApplyPatch>,
}

impl PreparedToolCall {
    pub(super) fn into_execution(
        self,
        mut context: ToolExecutionContext,
    ) -> (ToolTarget, Value, ToolExecutionContext) {
        context.bound_path = self.path;
        if let Some(leaf) = self.writable {
            context.attach_prepared_writable_leaf(leaf);
        }
        if let Some(patch) = self.patch {
            context.attach_prepared_apply_patch(patch);
        }
        (self.target, self.args, context)
    }
}

pub(crate) enum ToolPreparation {
    Ready(PreparedToolCall),
    Rejected {
        args: Option<Value>,
        class: ToolPermissionClass,
        error: ToolPreparationError,
    },
}

pub(crate) enum ToolPreparationError {
    InvalidJson(serde_json::Error),
    Unavailable,
    Scope(String),
    Delegation(String),
    Target(anyhow::Error),
}

impl ToolRegistry {
    pub(crate) async fn prepare_call(
        &self,
        name: &str,
        arguments: &str,
        path_scope: Option<&SubagentPathScope>,
        mode: Option<SubagentMode>,
        call_id: &str,
    ) -> Result<ToolPreparation> {
        let delegation = is_subagent_tool_name(name);
        let subagent = delegation || is_subagent_control_tool_name(name);
        let class = if subagent {
            classify_tool(name)
        } else {
            self.permission_class(name)
        };
        let args: Value = match serde_json::from_str(arguments) {
            Ok(args) => args,
            Err(error) => {
                return Ok(ToolPreparation::Rejected {
                    args: None,
                    class,
                    error: ToolPreparationError::InvalidJson(error),
                });
            }
        };
        let reject = |args, error| ToolPreparation::Rejected {
            args: Some(args),
            class,
            error,
        };
        let target = if subagent {
            let Some(mode) = mode else {
                return Ok(reject(args, ToolPreparationError::Unavailable));
            };
            if (delegation && !self.allows_delegation(name, mode))
                || (name == tool_names::TOOL_AGENT_SEND && mode != SubagentMode::Swarm)
            {
                return Ok(reject(args, ToolPreparationError::Unavailable));
            }
            ToolTarget::Subagent {
                name: name.to_owned(),
                request: ToolSubagentCall::prepare(name, &args, mode, Some(call_id.to_owned())),
            }
        } else {
            let Some(handler) = self.handler(name) else {
                return Ok(reject(args, ToolPreparationError::Unavailable));
            };
            if !self.allows(name) {
                return Ok(reject(
                    args,
                    ToolPreparationError::Scope(self.scope().rejection_message(name)),
                ));
            }
            ToolTarget::Handler(handler)
        };

        let root = self.workspace().root();
        let writable = if matches!(name, tool_names::TOOL_FS_WRITE | tool_names::TOOL_FS_APPEND)
            && let Some(path) = args.get("path").and_then(Value::as_str)
            && args.get("content").and_then(Value::as_str).is_some()
        {
            match prepare_writable_leaf(root, path) {
                Ok(leaf) => Some(leaf),
                Err(error) => return Ok(reject(args, ToolPreparationError::Target(error))),
            }
        } else {
            None
        };
        let (patch, args) = if name == tool_names::TOOL_EDIT_APPLY_PATCH {
            let workspace = Arc::clone(self.workspace());
            let (args_back, prepared) = tokio::task::spawn_blocking(move || {
                let prepared = prepare_apply_patch_targets(workspace.root(), &args);
                (args, prepared)
            })
            .await?;
            match prepared {
                Ok(patch) => (Some(patch), args_back),
                Err(error) => return Ok(reject(args_back, ToolPreparationError::Target(error))),
            }
        } else {
            (None, args)
        };
        let path = match BoundPath::prepare(root, name, &args) {
            Ok(path) => path,
            Err(error) if path_scope.is_some() && name == tool_names::TOOL_FS_MKDIR => {
                let reason =
                    format!("delegated path scope denied: cannot resolve mkdir path: {error}");
                return Ok(reject(args, ToolPreparationError::Delegation(reason)));
            }
            Err(error) => return Ok(reject(args, ToolPreparationError::Target(error))),
        };
        if let Some(scope) = path_scope
            && let Some(reason) = delegation_scope_denial(
                scope,
                name,
                writable.as_ref(),
                patch.as_ref(),
                path.as_ref().and_then(BoundPath::destination),
            )
        {
            return Ok(reject(args, ToolPreparationError::Delegation(reason)));
        }

        let (external, resource) = if let Some(patch) = &patch {
            (
                patch.external_workspace_access(),
                Some(patch.permission_resource(name)),
            )
        } else if let Some(leaf) = &writable {
            (
                leaf.external_workspace_access(),
                Some(leaf.permission_resource(name)),
            )
        } else if let Some(path) = &path {
            (path.external(root, &args), path.resource(name))
        } else {
            let resource = if delegation {
                None
            } else {
                permission_resource_for_tool(root, name, &args)
            };
            (
                external_workspace_access_for_tool(root, name, &args),
                resource,
            )
        };
        let trusted_artifacts = external.as_ref().is_some_and(|access| {
            if let Some(path) = &path {
                return path
                    .destination()
                    .is_some_and(|target| self.is_trusted_artifact_path(target));
            }
            access
                .paths
                .iter()
                .all(|path| self.is_trusted_artifact_path(Path::new(path)))
        });
        Ok(ToolPreparation::Ready(PreparedToolCall {
            target,
            path,
            args,
            class,
            resource,
            external,
            trusted_artifacts,
            delegated: path_scope.is_some() && is_delegation_path_scoped_tool(name),
            writable,
            patch,
        }))
    }
}
