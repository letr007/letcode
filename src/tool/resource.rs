use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::paths::{
    canonical_destination_path, canonical_existing_path, outside_existing_workspace_path,
    outside_new_workspace_path,
};
use super::{delegation, names, prepare_writable_leaf};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PermissionResource {
    Exact {
        tool: String,
        value: String,
    },
    ExactPath {
        tool: String,
        path: PathBuf,
    },
    Directory {
        tool: String,
        path: PathBuf,
    },
    PatchTargets {
        tool: String,
        paths: BTreeSet<PathBuf>,
    },
}

impl PermissionResource {
    pub fn summary(&self) -> String {
        match self {
            Self::Exact { tool, value } => format!("{tool}: {value}"),
            Self::ExactPath { tool, path } => format!("{tool}: {}", path_preview(path)),
            Self::Directory { tool, path } => format!("{tool}: {} (subtree)", path_preview(path)),
            Self::PatchTargets { tool, paths } => format!("{tool}: {} target path(s)", paths.len()),
        }
    }
}

/// Produces a readable path label without using a lossy representation as identity.
pub(super) fn path_preview(path: &Path) -> String {
    if let Some(path) = path.to_str() {
        return path.to_string();
    }

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = path.as_os_str().as_bytes();
        format!(
            "{} [raw-bytes:{}]",
            path.display(),
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )
    }

    #[cfg(not(unix))]
    path.display().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalWorkspaceAccess {
    pub paths: Vec<String>,
}

impl ExternalWorkspaceAccess {
    pub fn preview(&self) -> String {
        let mut text = String::from("Outside-workspace access requested:");
        for path in &self.paths {
            text.push_str("\n- ");
            text.push_str(path);
        }
        text
    }
}

pub(super) fn external_workspace_access_for_tool(
    root: &Path,
    name: &str,
    args: &Value,
) -> Option<ExternalWorkspaceAccess> {
    let mut paths = BTreeSet::new();

    match name {
        "fs__list" | "fs__read" => {
            if let Some(path) = args.get("path").and_then(Value::as_str)
                && let Some(path) = outside_existing_workspace_path(root, path)
            {
                paths.insert(path);
            }
        }
        "search__rg" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or(".");
            if let Some(path) = outside_existing_workspace_path(root, path) {
                paths.insert(path);
            }
        }
        "fs__write" | "fs__append" => {
            if let Some(path) = args.get("path").and_then(Value::as_str)
                && let Ok(prepared) = prepare_writable_leaf(root, path)
                && let Some(access) = prepared.external_workspace_access()
            {
                paths.extend(access.paths);
            }
        }
        "fs__mkdir" => {
            if let Some(path) = args.get("path").and_then(Value::as_str)
                && let Some(path) = outside_new_workspace_path(root, path)
            {
                paths.insert(path);
            }
        }
        "edit__apply_patch" => {
            if let Some(edits) = args.get("edits").and_then(Value::as_array) {
                for edit in edits {
                    if let Some(path) = edit.get("path").and_then(Value::as_str)
                        && let Some(path) = outside_existing_workspace_path(root, path)
                    {
                        paths.insert(path);
                    }
                }
            }
        }
        "code__ast_search" | "code__ast_replace_preview" => {
            if let Some(path) = args.get("path").and_then(Value::as_str)
                && let Some(path) = outside_existing_workspace_path(root, path)
            {
                paths.insert(path);
            }
        }
        names::TOOL_AGENT_EXPLORE
        | names::TOOL_AGENT_ORACLE
        | names::TOOL_AGENT_DESIGNER
        | names::TOOL_AGENT_LIBRARIAN
        | names::TOOL_AGENT_FIXER
        | names::TOOL_AGENT_GENERAL => {
            if let Some(entries) = args.get("owned_paths").and_then(Value::as_array) {
                for entry in entries {
                    if let Some(path) = entry.as_str()
                        && let Some(outside) =
                            delegation::outside_delegation_workspace_path(root, path)
                    {
                        paths.insert(outside);
                    }
                }
            }
        }
        _ => {}
    }

    if paths.is_empty() {
        None
    } else {
        Some(ExternalWorkspaceAccess {
            paths: paths.into_iter().collect(),
        })
    }
}

/// Build the narrowest stable resource identity used by session Allow Always grants.
/// Paths are canonicalized before comparison so spelling tricks and symlinks cannot widen a grant.
pub(super) fn permission_resource_for_tool(
    root: &Path,
    name: &str,
    args: &Value,
) -> Option<PermissionResource> {
    let exact_path = |path: &str| canonical_destination_path(root, path);
    let directory_path = |path: &str| canonical_existing_path(root, path);
    match name {
        names::TOOL_FS_READ => {
            let path = args.get("path")?.as_str()?;
            let canonical = canonical_existing_path(root, path)?;
            if canonical.is_dir() {
                Some(PermissionResource::Directory {
                    tool: name.into(),
                    path: canonical,
                })
            } else {
                Some(PermissionResource::ExactPath {
                    tool: name.into(),
                    path: canonical,
                })
            }
        }
        names::TOOL_FS_LIST
        | names::TOOL_SEARCH_RG
        | names::TOOL_CODE_AST_SEARCH
        | names::TOOL_CODE_AST_REPLACE_PREVIEW => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or(".");
            Some(PermissionResource::Directory {
                tool: name.into(),
                path: directory_path(path)?,
            })
        }
        names::TOOL_FS_WRITE | names::TOOL_FS_APPEND => {
            let path = args.get("path")?.as_str()?;
            Some(
                prepare_writable_leaf(root, path)
                    .ok()?
                    .permission_resource(name),
            )
        }
        names::TOOL_FS_MKDIR => {
            let path = args.get("path")?.as_str()?;
            Some(PermissionResource::ExactPath {
                tool: name.into(),
                path: exact_path(path)?,
            })
        }
        names::TOOL_EDIT_APPLY_PATCH => {
            let paths = args
                .get("edits")?
                .as_array()?
                .iter()
                .map(|edit| {
                    edit.get("path")
                        .and_then(Value::as_str)
                        .and_then(exact_path)
                })
                .collect::<Option<BTreeSet<_>>>()?;
            Some(PermissionResource::PatchTargets {
                tool: name.into(),
                paths,
            })
        }
        names::TOOL_SHELL_EXEC => Some(PermissionResource::Exact {
            tool: name.into(),
            value: args.get("command")?.as_str()?.trim().to_string(),
        }),
        names::TOOL_MEMORY_EDIT => Some(PermissionResource::Exact {
            tool: name.into(),
            value: args.get("scope")?.as_str()?.to_string(),
        }),
        _ => Some(PermissionResource::Exact {
            tool: name.into(),
            value: canonical_json(args),
        }),
    }
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|key| format!(
                        "{}:{}",
                        serde_json::to_string(key).expect("string"),
                        canonical_json(&map[key])
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        _ => serde_json::to_string(value).expect("serializable JSON"),
    }
}
