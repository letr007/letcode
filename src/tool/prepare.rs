use super::{
    ExternalWorkspaceAccess, PermissionResource, PreparedApplyPatch, PreparedWritableLeaf,
    SubagentPathScope, ToolExecutionContext, ToolPermissionClass, ToolRegistry,
    delegation_scope_denial, external_workspace_access_for_tool, is_delegation_path_scoped_tool,
    permission_resource_for_tool, prepare_apply_patch_targets, prepare_writable_leaf,
};
use crate::tool_names;
use anyhow::Result;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub(crate) struct VirtualTool {
    pub class: ToolPermissionClass,
    pub available: bool,
    pub allowed: bool,
    pub delegation: bool,
}

pub(crate) struct PreparedToolCall {
    pub args: Value,
    pub class: ToolPermissionClass,
    pub resource: Option<PermissionResource>,
    pub external: Option<ExternalWorkspaceAccess>,
    pub trusted_artifacts: bool,
    pub delegated: bool,
    writable: Option<PreparedWritableLeaf>,
    patch: Option<PreparedApplyPatch>,
}

impl PreparedToolCall {
    pub(crate) fn into_execution(
        self,
        mut context: ToolExecutionContext,
    ) -> (Value, ToolExecutionContext) {
        if let Some(leaf) = self.writable {
            context.attach_prepared_writable_leaf(leaf);
        }
        if let Some(patch) = self.patch {
            context.attach_prepared_apply_patch(patch);
        }
        (self.args, context)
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
        virtual_tool: Option<VirtualTool>,
    ) -> Result<ToolPreparation> {
        let class = virtual_tool
            .as_ref()
            .map_or_else(|| self.permission_class(name), |tool| tool.class);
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
        if !virtual_tool
            .as_ref()
            .map_or_else(|| self.contains(name), |tool| tool.available)
        {
            return Ok(reject(args, ToolPreparationError::Unavailable));
        }
        if !virtual_tool
            .as_ref()
            .map_or_else(|| self.allows(name), |tool| tool.allowed)
        {
            return Ok(reject(
                args,
                ToolPreparationError::Scope(self.scope().rejection_message(name)),
            ));
        }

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
        if let Some(scope) = path_scope
            && let Some(reason) =
                delegation_scope_denial(root, scope, name, &args, writable.as_ref(), patch.as_ref())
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
        } else {
            let resource = if virtual_tool.is_some_and(|tool| tool.delegation) {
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
            access
                .paths
                .iter()
                .all(|path| self.is_trusted_artifact_path(Path::new(path)))
        });
        Ok(ToolPreparation::Ready(PreparedToolCall {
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
