use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::tool::ToolPermissionClass;

pub(crate) mod review;
pub(crate) use review::{
    AutoReviewOutcome, AutoReviewResolution, ParsedReview, ResolutionSink, ReviewOutput,
    StickyAutoReviewer, build_review_prompt, one_line, parse_review_output, prepare_review_prompt,
    record_auto_decision,
};
#[cfg(test)]
pub(crate) use review::{expert_review_prompt, parse_reviewer_output};

pub use crate::configuration::PermissionMode;

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Default => "default",
            Self::Auto => "auto",
            Self::Yolo => "yolo",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "safe" => Some(Self::Safe),
            "default" => Some(Self::Default),
            "auto" => Some(Self::Auto),
            "yolo" | "solo" => Some(Self::Yolo),
            _ => None,
        }
    }
}

impl std::fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The explicit result of an interactive permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionApproval {
    Deny,
    AllowOnce,
    AllowAlways,
}

impl PermissionApproval {
    pub fn allowed(self) -> bool {
        !matches!(self, Self::Deny)
    }
}

#[derive(Debug, Clone)]
pub struct PermissionRequest {
    pub call_id: Option<String>,
    pub tool: String,
    pub args: Value,
    pub class: ToolPermissionClass,
    pub summary: String,
    pub preview: Option<String>,
    pub(crate) external: Option<crate::tool::ExternalWorkspaceAccess>,
    pub can_allow_always: bool,
    pub grant_summary: Option<String>,
}

/// A canonical, session-local description of what an Allow Always approval covers.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PermissionResource {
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
pub(crate) fn path_preview(path: &Path) -> String {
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
