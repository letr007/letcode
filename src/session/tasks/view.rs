use serde_json::Value;

use crate::agent::{agent_name_for_subagent_tool, is_subagent_tool_name};
use crate::session::{SessionEvent, SessionTransportEvent, ToolFinishedEvent, ToolStartedEvent};
use crate::tool::names::{TOOL_AGENT_CANCEL, TOOL_AGENT_WAIT};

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
    pub started_at_ms: u64,
    pub kind: SessionTaskKind,
    pub status: SessionTaskStatus,
    pub stop_id: Option<String>,
    pub name: String,
    pub title: String,
    pub detail: String,
    pub child_session_id: Option<String>,
    foreground_call_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SessionTasks {
    items: Vec<SessionTask>,
}

impl SessionTasks {
    pub(crate) fn items(&self) -> &[SessionTask] {
        &self.items
    }

    pub(in crate::session) fn stop_status(
        &self,
        kind: SessionTaskKind,
        id: &str,
    ) -> Option<SessionTaskStatus> {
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

    fn remove_call(&mut self, call_id: &str) -> bool {
        self.remove_matching(|task| task.foreground_call_id.as_deref() == Some(call_id))
    }

    fn remove_run(&mut self, run_id: &str) -> bool {
        self.remove_matching(|task| {
            task.kind == SessionTaskKind::Subagent && task.stop_id.as_deref() == Some(run_id)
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
                self.remove_call(&event.call_id)
            }
            SessionTransportEvent::TurnFinished { .. } => {
                self.remove_matching(|task| task.foreground_call_id.is_some())
            }
            SessionTransportEvent::SubagentRunReady {
                background,
                parent_session_id,
                call_id,
                run_id,
                child_session_id,
            } if parent_session_id == session_id => {
                self.bind_subagent(call_id, run_id, Some(child_session_id), *background)
            }
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                parent_tool_call_id: Some(call_id),
                event: SessionEvent::TurnStarted,
                ..
            } => {
                if let Some(task) = self.items.iter_mut().find(|task| {
                    task.foreground_call_id.as_deref() == Some(call_id.as_str())
                        && task.child_session_id.is_none()
                }) {
                    task.child_session_id = Some(child_session_id.clone());
                    return true;
                }
                false
            }
            SessionTransportEvent::BackgroundSubagentCompleted {
                parent_session_id,
                result,
                ..
            } if parent_session_id == session_id => self.remove_run(&result.run_id),
            SessionTransportEvent::BackgroundShellStarted {
                task_id,
                session_id: owner,
                command,
                title,
            } if owner.as_deref().is_none_or(|owner| owner == session_id) => {
                let detail = crate::session::redact::restore_session_text(session_id, command);
                let title = title
                    .as_deref()
                    .map(|t| crate::session::redact::restore_session_text(session_id, t))
                    .unwrap_or_else(|| detail.clone());
                let view = SessionTask {
                    id: task_id.clone(),
                    started_at_ms: crate::projection::timing::now_ms(),
                    kind: SessionTaskKind::Shell,
                    status: SessionTaskStatus::Running,
                    stop_id: owner.as_ref().map(|_| task_id.clone()),
                    name: "shell".to_string(),
                    title,
                    detail,
                    child_session_id: None,
                    foreground_call_id: None,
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
        let detail = crate::session::redact::restore_session_text(session_id, detail_raw);
        let title_raw = arguments
            .as_ref()
            .and_then(|args| args.get("title"))
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(detail_raw);
        let title = crate::session::redact::restore_session_text(session_id, title_raw);
        let view = SessionTask {
            id: event.call_id.clone(),
            started_at_ms: crate::projection::timing::now_ms(),
            kind: SessionTaskKind::Subagent,
            status: SessionTaskStatus::Running,
            stop_id: None,
            name: name.to_string(),
            title,
            detail,
            child_session_id: None,
            foreground_call_id: Some(event.call_id.clone()),
        };
        self.start(view)
    }

    fn start(&mut self, view: SessionTask) -> bool {
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|t| t.kind == view.kind && t.id == view.id && t.stop_id == view.stop_id)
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
        if !is_subagent && !matches!(event.name.as_str(), TOOL_AGENT_WAIT | TOOL_AGENT_CANCEL) {
            return false;
        }
        let output = event
            .output
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let data = output.as_ref().and_then(|output| output.get("data"));
        let run_id = data
            .and_then(|data| data.get("run_id"))
            .and_then(Value::as_str);
        let active = data
            .and_then(|data| data.get("active"))
            .and_then(Value::as_bool);
        if is_subagent {
            return match (run_id, active) {
                (Some(run), Some(true)) => self.bind_subagent(
                    &event.call_id,
                    run,
                    data.and_then(|data| data.get("child_session_id"))
                        .and_then(Value::as_str),
                    true,
                ),
                (Some(run), _) => self.remove_run(run),
                (None, _) => self.remove_call(&event.call_id),
            };
        }
        let (Some(run), Some(data)) = (run_id, data) else {
            return false;
        };
        if event.name == TOOL_AGENT_WAIT {
            return active == Some(false) && self.remove_run(run);
        }
        match data.get("cancellation_requested").and_then(Value::as_bool) {
            Some(true) => self.apply_stop_outcome(
                SessionTaskKind::Subagent,
                run,
                SessionTaskStopOutcome::Requested,
            ),
            Some(false) if data.pointer("/job/active").and_then(Value::as_bool) == Some(false) => {
                self.remove_run(run)
            }
            _ => false,
        }
    }

    fn bind_subagent(
        &mut self,
        call_id: &str,
        run_id: &str,
        child_id: Option<&str>,
        background: bool,
    ) -> bool {
        let Some(task) = self.items.iter_mut().find(|task| {
            task.foreground_call_id.as_deref() == Some(call_id)
                && task
                    .stop_id
                    .as_deref()
                    .is_none_or(|current| current == run_id)
        }) else {
            return false;
        };
        if background {
            task.foreground_call_id = None;
        }
        let mut changed = false;
        if task.stop_id.is_none() {
            task.id = run_id.into();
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
#[path = "../../../tests/internal/session/tasks/view/view_tests.rs"]
mod tests;
