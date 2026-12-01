use serde_json::Value;

use crate::agent::{agent_name_for_subagent_tool, is_subagent_tool_name};
use crate::session::{SessionTransportEvent, ToolFinishedEvent, ToolStartedEvent};
use crate::tool_names::TOOL_AGENT_WAIT;

use super::protocol::{RunningTaskKind, RunningTaskView};

struct RunningTask {
    view: RunningTaskView,
    run_id: Option<String>,
}

#[derive(Default)]
pub(super) struct RunningTasks {
    items: Vec<RunningTask>,
}

impl RunningTasks {
    pub(super) fn snapshot(&self) -> Vec<RunningTaskView> {
        self.items.iter().map(|task| task.view.clone()).collect()
    }

    pub(super) fn apply(&mut self, event: &SessionTransportEvent, session_id: &str) -> bool {
        match event {
            SessionTransportEvent::ToolStarted(event) => self.start_subagent(event, session_id),
            SessionTransportEvent::ToolFinished(event) => self.finish_tool(event),
            SessionTransportEvent::ToolCancelled(event) => {
                self.remove_subagent_call(&event.call_id)
            }
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                parent_tool_call_id: Some(call_id),
                ..
            } => {
                if let Some(task) = self.items.iter_mut().find(|task| {
                    task.view.kind == RunningTaskKind::Subagent
                        && task.view.id == *call_id
                        && task.view.child_session_id.as_deref() != Some(child_session_id.as_str())
                }) {
                    task.view.child_session_id = Some(child_session_id.clone());
                    return true;
                }
                false
            }
            SessionTransportEvent::BackgroundSubagentCompleted {
                parent_tool_call_id,
                result,
            } => {
                let count = self.items.len();
                self.items.retain(|task| {
                    task.view.kind != RunningTaskKind::Subagent
                        || (task.run_id.as_deref() != Some(&result.run_id)
                            && parent_tool_call_id.as_deref() != Some(&task.view.id))
                });
                self.items.len() != count
            }
            SessionTransportEvent::BackgroundShellStarted {
                task_id,
                session_id: owner,
                command,
                title,
            } if owner.as_deref().is_none_or(|owner| owner == session_id) => {
                let detail = crate::redact::restore_session_text(session_id, command);
                let title = title
                    .as_deref()
                    .map(|t| crate::redact::restore_session_text(session_id, t))
                    .unwrap_or_else(|| detail.clone());
                let view = RunningTaskView {
                    id: task_id.clone(),
                    kind: RunningTaskKind::Shell,
                    name: "shell".to_string(),
                    title,
                    detail,
                    child_session_id: None,
                };
                if let Some(existing) = self
                    .items
                    .iter_mut()
                    .find(|t| t.view.kind == RunningTaskKind::Shell && t.view.id == *task_id)
                {
                    existing.view = view;
                } else {
                    self.items.push(RunningTask { view, run_id: None });
                }
                true
            }
            SessionTransportEvent::BackgroundShellCompleted { task_id } => {
                let count = self.items.len();
                self.items.retain(|task| {
                    task.view.kind != RunningTaskKind::Shell || task.view.id != *task_id
                });
                self.items.len() != count
            }
            SessionTransportEvent::SessionStarted { .. }
            | SessionTransportEvent::SessionResumed { .. } => {
                let changed = !self.items.is_empty();
                self.items.clear();
                changed
            }
            _ => false,
        }
    }

    fn start_subagent(&mut self, event: &ToolStartedEvent, session_id: &str) -> bool {
        let Some(name) = agent_name_for_subagent_tool(&event.name) else {
            return false;
        };
        let arguments = event
            .arguments
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let detail_raw = arguments
            .as_ref()
            .and_then(|args| {
                args.get("objective")
                    .and_then(Value::as_str)
                    .or_else(|| args.get("task").and_then(Value::as_str))
            })
            .unwrap_or(&event.summary);
        let detail = crate::redact::restore_session_text(session_id, detail_raw);
        let title_raw = arguments
            .as_ref()
            .and_then(|args| args.get("title"))
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(detail_raw);
        let title = crate::redact::restore_session_text(session_id, title_raw);
        let view = RunningTaskView {
            id: event.call_id.clone(),
            kind: RunningTaskKind::Subagent,
            name: name.to_string(),
            title,
            detail,
            child_session_id: None,
        };
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|t| t.view.kind == RunningTaskKind::Subagent && t.view.id == event.call_id)
        {
            let existing_child = existing.view.child_session_id.clone();
            existing.view = RunningTaskView {
                child_session_id: existing_child,
                ..view
            };
        } else {
            self.items.push(RunningTask { view, run_id: None });
        }
        true
    }

    fn finish_tool(&mut self, event: &ToolFinishedEvent) -> bool {
        let is_subagent = is_subagent_tool_name(&event.name);
        if !is_subagent && event.name != TOOL_AGENT_WAIT {
            return false;
        }
        let output = event
            .output
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let data = output.as_ref().and_then(|output| output.get("data"));
        if is_subagent {
            if let Some(data) = data
                && data.get("active").and_then(Value::as_bool) == Some(true)
            {
                let mut changed = false;
                if let Some(task) = self.items.iter_mut().find(|task| {
                    task.view.kind == RunningTaskKind::Subagent && task.view.id == event.call_id
                }) {
                    task.run_id = data
                        .get("run_id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if let Some(child_id) = data.get("child_session_id").and_then(Value::as_str)
                        && task.view.child_session_id.as_deref() != Some(child_id)
                    {
                        task.view.child_session_id = Some(child_id.to_string());
                        changed = true;
                    }
                }
                return changed;
            }
            return self.remove_subagent_call(&event.call_id);
        }
        if let Some(data) = data
            && data.get("active").and_then(Value::as_bool) == Some(false)
            && let Some(run_id) = data.get("run_id").and_then(Value::as_str)
        {
            let count = self.items.len();
            self.items
                .retain(|task| task.run_id.as_deref() != Some(run_id));
            return self.items.len() != count;
        }
        false
    }

    fn remove_subagent_call(&mut self, call_id: &str) -> bool {
        let count = self.items.len();
        self.items
            .retain(|task| task.view.kind != RunningTaskKind::Subagent || task.view.id != call_id);
        self.items.len() != count
    }
}
