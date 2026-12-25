use serde_json::Value;

use crate::agent::{agent_name_for_subagent_tool, is_subagent_tool_name};
use crate::session::{SessionTransportEvent, ToolFinishedEvent, ToolStartedEvent};
use crate::tool_names::TOOL_AGENT_WAIT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionTaskKind {
    Shell,
    Subagent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionTaskStatus {
    Running,
    Stopping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionTaskStopOutcome {
    Requested,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionTask {
    pub id: String,
    pub kind: SessionTaskKind,
    pub status: SessionTaskStatus,
    pub stop_id: Option<String>,
    pub name: String,
    pub title: String,
    pub detail: String,
    pub child_session_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SessionTasks {
    items: Vec<SessionTask>,
}

impl SessionTasks {
    pub(crate) fn items(&self) -> &[SessionTask] {
        &self.items
    }

    pub(super) fn stop_status(&self, kind: SessionTaskKind, id: &str) -> Option<SessionTaskStatus> {
        self.items
            .iter()
            .find(|task| task.kind == kind && task.stop_id.as_deref() == Some(id))
            .map(|task| task.status)
    }

    fn apply_stop_outcome(
        &mut self,
        kind: SessionTaskKind,
        id: &str,
        outcome: SessionTaskStopOutcome,
    ) -> bool {
        let matches = |task: &SessionTask| task.kind == kind && task.stop_id.as_deref() == Some(id);
        match outcome {
            SessionTaskStopOutcome::Requested => {
                let Some(task) = self.items.iter_mut().find(|task| matches(task)) else {
                    return false;
                };
                let changed = task.status != SessionTaskStatus::Stopping;
                task.status = SessionTaskStatus::Stopping;
                changed
            }
            SessionTaskStopOutcome::Finished => self.remove_matching(matches),
        }
    }

    fn remove_matching(&mut self, matches: impl Fn(&SessionTask) -> bool) -> bool {
        let count = self.items.len();
        self.items.retain(|task| !matches(task));
        self.items.len() != count
    }

    fn remove_subagent(&mut self, call_id: Option<&str>, run_id: Option<&str>) -> bool {
        self.remove_matching(|task| {
            task.kind == SessionTaskKind::Subagent
                && (match (run_id, task.stop_id.as_deref()) {
                    (Some(run), Some(target)) => run == target,
                    _ => call_id == Some(task.id.as_str()),
                })
        })
    }

    pub(crate) fn apply(&mut self, event: &SessionTransportEvent, session_id: &str) -> bool {
        match event {
            SessionTransportEvent::TaskStopChanged {
                session_id: owner,
                kind,
                id,
                outcome,
            } if owner == session_id => self.apply_stop_outcome(*kind, id, *outcome),
            SessionTransportEvent::ToolStarted(event) => self.start_subagent(event, session_id),
            SessionTransportEvent::ToolFinished(event) => self.finish_tool(event),
            SessionTransportEvent::ToolCancelled(event) if is_subagent_tool_name(&event.name) => {
                self.remove_subagent(Some(&event.call_id), None)
            }
            SessionTransportEvent::SubagentRunReady {
                parent_session_id,
                call_id,
                run_id,
                child_session_id,
            } if parent_session_id == session_id => {
                self.bind_subagent(call_id, Some(run_id), Some(child_session_id))
            }
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                parent_tool_call_id: Some(call_id),
                ..
            } => {
                if let Some(task) = self.items.iter_mut().find(|task| {
                    task.kind == SessionTaskKind::Subagent
                        && task.id == *call_id
                        && task.child_session_id.is_none()
                }) {
                    task.child_session_id = Some(child_session_id.clone());
                    return true;
                }
                false
            }
            SessionTransportEvent::BackgroundSubagentCompleted {
                parent_session_id,
                parent_tool_call_id,
                result,
            } if parent_session_id == session_id => {
                self.remove_subagent(parent_tool_call_id.as_deref(), Some(&result.run_id))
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
                let view = SessionTask {
                    id: task_id.clone(),
                    kind: SessionTaskKind::Shell,
                    status: SessionTaskStatus::Running,
                    stop_id: owner.as_ref().map(|_| task_id.clone()),
                    name: "shell".to_string(),
                    title,
                    detail,
                    child_session_id: None,
                };
                self.start(view)
            }
            SessionTransportEvent::BackgroundShellCompleted {
                task_id,
                session_id: owner,
            } if owner.as_deref().is_none_or(|owner| owner == session_id) => {
                self.remove_matching(|task| {
                    task.kind == SessionTaskKind::Shell
                        && task.id == *task_id
                        && task.stop_id.is_some() == owner.is_some()
                })
            }
            SessionTransportEvent::SessionStarted { .. }
            | SessionTransportEvent::SessionResumed {
                source: crate::session::SessionResumeSource::Loaded,
                ..
            } => {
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
            .and_then(|args| args.get("task").and_then(Value::as_str))
            .unwrap_or(&event.summary);
        let detail = crate::redact::restore_session_text(session_id, detail_raw);
        let title_raw = arguments
            .as_ref()
            .and_then(|args| args.get("title"))
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(detail_raw);
        let title = crate::redact::restore_session_text(session_id, title_raw);
        let view = SessionTask {
            id: event.call_id.clone(),
            kind: SessionTaskKind::Subagent,
            status: SessionTaskStatus::Running,
            stop_id: None,
            name: name.to_string(),
            title,
            detail,
            child_session_id: None,
        };
        self.start(view)
    }

    fn start(&mut self, view: SessionTask) -> bool {
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|t| t.kind == view.kind && t.id == view.id)
        {
            existing.title = view.title;
            existing.detail = view.detail;
        } else {
            self.items.push(view);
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
                return self.bind_subagent(
                    &event.call_id,
                    data.get("run_id").and_then(Value::as_str),
                    data.get("child_session_id").and_then(Value::as_str),
                );
            }
        } else if !data
            .is_some_and(|data| data.get("active").and_then(Value::as_bool) == Some(false))
        {
            return false;
        }
        self.remove_subagent(
            is_subagent.then_some(event.call_id.as_str()),
            data.and_then(|data| data.get("run_id"))
                .and_then(Value::as_str),
        )
    }

    fn bind_subagent(
        &mut self,
        call_id: &str,
        run_id: Option<&str>,
        child_id: Option<&str>,
    ) -> bool {
        let Some(task) = self.items.iter_mut().find(|task| {
            task.kind == SessionTaskKind::Subagent
                && task.id == call_id
                && task.status == SessionTaskStatus::Running
        }) else {
            return false;
        };
        let mut changed = false;
        if let Some(run_id) = run_id
            && task.stop_id.as_deref() != Some(run_id)
        {
            task.stop_id = Some(run_id.into());
            changed = true;
        }
        if let Some(child_id) = child_id
            && task.child_session_id.as_deref() != Some(child_id)
        {
            task.child_session_id = Some(child_id.into());
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/tasks/tasks_tests.rs"]
mod tests;
