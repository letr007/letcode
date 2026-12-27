use serde_json::Value;

use crate::tool::ToolPermissionClass;

pub(crate) mod review;
pub(crate) use review::{
    AutoReviewOutcome, AutoReviewResolution, AutoReviewService, ParsedReview, ResolutionSink,
    ReviewOutput, StickyAutoReviewer, build_review_prompt, one_line, parse_review_output,
    prepare_review_prompt,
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
