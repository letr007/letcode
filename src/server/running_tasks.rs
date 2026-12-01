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
            SessionTransportEvent::ToolStarted(event) => self.start_subagent(event),
            SessionTransportEvent::ToolFinished(event) => self.finish_tool(event),
            SessionTransportEvent::ToolCancelled(event) => {
                self.remove_subagent_call(&event.call_id)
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
                let view = RunningTaskView {
                    id: task_id.clone(),
                    kind: RunningTaskKind::Shell,
                    name: "shell".to_string(),
                    title: title.clone().unwrap_or_else(|| command.clone()),
                    detail: command.clone(),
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

    fn start_subagent(&mut self, event: &ToolStartedEvent) -> bool {
        let Some(name) = agent_name_for_subagent_tool(&event.name) else {
            return false;
        };
        let arguments = event
            .arguments
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let detail = arguments
            .as_ref()
            .and_then(|args| {
                args.get("objective")
                    .and_then(Value::as_str)
                    .or_else(|| args.get("task").and_then(Value::as_str))
            })
            .unwrap_or(&event.summary)
            .to_string();
        let title = arguments
            .as_ref()
            .and_then(|args| args.get("title"))
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(&detail)
            .to_string();
        let view = RunningTaskView {
            id: event.call_id.clone(),
            kind: RunningTaskKind::Subagent,
            name: name.to_string(),
            title,
            detail,
        };
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|t| t.view.kind == RunningTaskKind::Subagent && t.view.id == event.call_id)
        {
            existing.view = view;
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
                if let Some(task) = self.items.iter_mut().find(|task| {
                    task.view.kind == RunningTaskKind::Subagent && task.view.id == event.call_id
                }) {
                    task.run_id = data
                        .get("run_id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                return false;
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
