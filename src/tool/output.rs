use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ToolError, ToolResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutputStream {
    Stdout,
    Stderr,
}

impl ToolOutputStream {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }

    pub fn truncated_key(self) -> &'static str {
        match self {
            Self::Stdout => "stdout_truncated",
            Self::Stderr => "stderr_truncated",
        }
    }
}

impl ToolResult {
    pub(crate) fn hosted(name: &str, status: &str) -> Self {
        let data = serde_json::json!({ "status": status });
        if status == "completed" {
            Self::ok(name, data)
        } else {
            Self::err_with_data(name, status, data)
        }
    }

    pub fn ok(tool: impl Into<String>, data: Value) -> Self {
        Self {
            ok: true,
            tool: tool.into(),
            data: Some(data),
            attachments: Vec::new(),
            error: None,
            model_text: None,
        }
    }

    pub fn err(tool: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            tool: tool.into(),
            data: None,
            attachments: Vec::new(),
            error: Some(ToolError {
                message: message.into(),
                recoverable: true,
            }),
            model_text: None,
        }
    }

    pub fn err_with_data(tool: impl Into<String>, message: impl Into<String>, data: Value) -> Self {
        Self {
            ok: false,
            tool: tool.into(),
            data: Some(data),
            attachments: Vec::new(),
            error: Some(ToolError {
                message: message.into(),
                recoverable: true,
            }),
            model_text: None,
        }
    }

    pub fn with_attachments(
        mut self,
        attachments: Vec<crate::projection::user_content::UserAttachment>,
    ) -> Self {
        self.attachments = attachments;
        self
    }

    /// Replaces `data` with this text in the model-facing history; UIs keep reading `data`.
    pub fn with_model_text(mut self, text: Option<String>) -> Self {
        self.model_text = text;
        self
    }

    pub fn for_text_history(&self) -> Self {
        let mut output = self.clone();
        output.attachments.clear();
        if let Some(text) = output.model_text.take() {
            output.data = Some(Value::String(text));
        }
        output
    }
}

pub type ToolOutputEmitter<'a> = &'a mut (dyn FnMut(ToolOutputStream, String) -> Result<()> + Send);
