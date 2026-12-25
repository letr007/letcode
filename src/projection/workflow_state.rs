use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TodoStatus {
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "in_progress")]
    InProgress,
    #[serde(rename = "blocked")]
    Blocked,
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "cancelled")]
    Cancelled,
}

impl TodoStatus {
    fn label(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoItem {
    pub id: String,
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub(crate) struct WorkflowState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<TodoItem>,
}

impl WorkflowState {
    pub(crate) fn is_empty(&self) -> bool {
        self.todos.is_empty()
    }

    pub(crate) fn render_compaction_reminder(&self) -> Option<String> {
        let open = self
            .todos
            .iter()
            .filter(|todo| !matches!(todo.status, TodoStatus::Completed | TodoStatus::Cancelled))
            .map(|todo| format!("- {} [{}]: {}", todo.id, todo.status.label(), todo.content))
            .collect::<Vec<_>>();
        if open.is_empty() {
            return None;
        }
        Some(format!(
            "[workflow-state] Earlier conversation was summarized into the history above. This session state is still active:\nOpen todos:\n{}\nContinue the current task; do not repeat work that is already done.",
            open.join("\n")
        ))
    }
}

#[cfg(test)]
#[path = "../../tests/internal/projection/workflow_state/workflow_state_tests.rs"]
mod tests;
