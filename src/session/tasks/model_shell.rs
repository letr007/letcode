use crate::event_store::BackgroundShellResult;
use crate::session::engine::{SessionEngineCommand, SessionEngineControl};
use crate::session::manager::next_id;
use crate::session::redact::Redactor;
use crate::session::runner::SessionTransportEventSender;
use crate::session::{ErrorEvent, SessionTransportEvent, TranscriptRecorder};
use crate::tool::background::{
    ShellLaunch, ShellOutputChunk, ShellPromotion, ShellTaskState, ShellTerminal, ToolShellHandle,
    ToolShellTasks,
};
use anyhow::{Result, anyhow};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{Notify, mpsc};

const MAX_BACKGROUND_TASKS: usize = 8;

#[derive(Debug, Clone)]
pub(crate) struct SessionShellOutcome {
    pub task_id: String,
    pub command: String,
    pub state: ShellTaskState,
    pub duration_ms: u64,
    pub output_bytes: u64,
    pub output_path: Option<String>,
    pub preview: String,
}

#[derive(Clone)]
pub(crate) struct SessionShellTasks(Arc<Inner>);

struct Inner {
    session_id: String,
    transcript: Weak<Mutex<TranscriptRecorder>>,
    events: SessionTransportEventSender,
    controls: mpsc::UnboundedSender<SessionEngineControl>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    redactor: Option<Arc<Redactor>>,
    tasks: HashMap<String, Task>,
}

struct Task {
    command: String,
    title: Option<String>,
    handle: ToolShellHandle,
    state: ShellTaskState,
    background: bool,
    branch: Option<String>,
    observed: bool,
    waiters: usize,
    changed: Arc<Notify>,
    deferred: Option<SessionShellOutcome>,
}

struct Wait<'a> {
    tasks: &'a SessionShellTasks,
    id: &'a str,
    changed: Arc<Notify>,
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        let mut state = self.tasks.0.state.lock().expect("shell tasks poisoned");
        if let Some(task) = state.tasks.get_mut(self.id) {
            task.waiters -= 1;
            if task.waiters == 0
                && let Some(outcome) = task.deferred.take()
                && !task.observed
            {
                self.tasks.deliver(outcome);
            }
        }
    }
}

impl SessionShellTasks {
    pub(in crate::session) fn new(
        session_id: String,
        transcript: Weak<Mutex<TranscriptRecorder>>,
        events: SessionTransportEventSender,
        controls: mpsc::UnboundedSender<SessionEngineControl>,
    ) -> Self {
        Self(Arc::new(Inner {
            session_id,
            transcript,
            events,
            controls,
            state: Mutex::default(),
        }))
    }

    pub(in crate::session) fn set_redactor(&self, redactor: Option<Arc<Redactor>>) {
        self.0.state.lock().expect("shell tasks poisoned").redactor = redactor;
    }

    pub(in crate::session) fn close_deliveries(&self) {
        for task in self
            .0
            .state
            .lock()
            .expect("shell tasks poisoned")
            .tasks
            .values_mut()
        {
            task.observed = true;
        }
    }

    pub(in crate::session) fn should_deliver(&self, outcome: &SessionShellOutcome) -> bool {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        let Some(task) = state.tasks.get_mut(&outcome.task_id) else {
            return false;
        };
        if task.observed {
            return false;
        }
        if task.waiters != 0 {
            task.deferred = Some(outcome.clone());
            return false;
        }
        task.observed = true;
        true
    }

    fn deliver(&self, outcome: SessionShellOutcome) {
        let _ = self.0.controls.send(SessionEngineControl::Command(
            SessionEngineCommand::BackgroundShellCompleted { outcome },
        ));
    }

    fn stop(&self, id: &str, accept_stopping: bool) -> bool {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        let Some(task) = state
            .tasks
            .get_mut(id)
            .filter(|task| task.background && !task.state.is_terminal())
        else {
            return false;
        };
        task.handle.cancel() || accept_stopping
    }

    pub(in crate::session) fn request_cancel(&self, id: &str) -> bool {
        self.stop(id, true)
    }

    pub(in crate::session) fn cancel_all(&self) {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        for task in state.tasks.values_mut() {
            task.observed = true;
            task.handle.cancel();
        }
    }

    pub(crate) async fn shutdown(&self) {
        let exits: Vec<_> = {
            let mut state = self.0.state.lock().expect("shell tasks poisoned");
            state
                .tasks
                .values_mut()
                .map(|task| {
                    task.observed = true;
                    task.handle.stop()
                })
                .collect()
        };
        for exit in exits {
            exit.await;
        }
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        for (_, task) in state.tasks.drain() {
            task.changed.notify_waiters();
        }
    }

    fn mask(&self, redactor: Option<&Redactor>, text: &str) -> Result<String> {
        match redactor {
            Some(redactor) => {
                crate::session::redact::mask_text(redactor, Some(&self.0.session_id), text)
            }
            None => Ok(text.to_owned()),
        }
    }

    fn record_end(
        &self,
        task_id: &str,
        branch: Option<String>,
        result: Result<BackgroundShellResult>,
    ) -> bool {
        let recorded = result.and_then(|result| {
            if let Some(recorder) = self.0.transcript.upgrade() {
                recorder
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?
                    .record_background_shell_finished(task_id.to_owned(), result, branch)?;
            }
            Ok(())
        });
        if let Err(error) = &recorded {
            let _ = self
                .0
                .events
                .send(SessionTransportEvent::Error(ErrorEvent::new(
                    error.to_string(),
                )));
        }
        let _ = self
            .0
            .events
            .send(SessionTransportEvent::BackgroundShellCompleted {
                task_id: task_id.to_owned(),
                session_id: Some(self.0.session_id.clone()),
            });
        recorded.is_ok()
    }
}

#[async_trait::async_trait]
impl ToolShellTasks for SessionShellTasks {
    fn reserve(&self, command: &str, title: Option<&str>) -> Result<ShellLaunch> {
        let id = format!("bg-{}", next_id());
        let (handle, launch) = ToolShellHandle::prepare(id.clone());
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        state.tasks.insert(
            id,
            Task {
                command: command.to_owned(),
                title: title.map(str::to_owned),
                handle,
                state: ShellTaskState::Running,
                background: false,
                branch: None,
                observed: false,
                waiters: 0,
                changed: Arc::new(Notify::new()),
                deferred: None,
            },
        );
        Ok(launch)
    }

    fn promote(&self, id: &str) -> Result<ShellPromotion> {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        let State { tasks, redactor } = &mut *state;
        let active = tasks
            .values()
            .filter(|task| task.background && !task.state.is_terminal())
            .count();
        let Some(task) = tasks.get_mut(id) else {
            return Ok(ShellPromotion::AlreadyCompleted);
        };
        if active >= MAX_BACKGROUND_TASKS {
            return Ok(ShellPromotion::Rejected);
        }
        if let Some(recorder) = self.0.transcript.upgrade() {
            let command = self.mask(redactor.as_deref(), &task.command)?;
            task.branch = recorder
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?
                .record_background_shell_started(id.to_owned(), command)?;
        }
        task.background = true;
        let _ = self
            .0
            .events
            .send(SessionTransportEvent::BackgroundShellStarted {
                task_id: id.to_owned(),
                session_id: Some(self.0.session_id.clone()),
                command: task.command.clone(),
                title: task.title.take(),
            });
        Ok(ShellPromotion::Registered)
    }

    fn failed(&self, id: &str, reason: &str) {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        if let Some(task) = state.tasks.remove(id)
            && task.background
        {
            let result = self
                .mask(state.redactor.as_deref(), reason)
                .map(|reason| BackgroundShellResult::Failed { reason });
            self.record_end(id, task.branch, result);
            task.changed.notify_waiters();
        }
    }

    fn discarded(&self, id: &str) {
        self.0
            .state
            .lock()
            .expect("shell tasks poisoned")
            .tasks
            .remove(id);
    }

    fn finished(&self, id: &str, terminal: ShellTerminal) {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        let State { tasks, redactor } = &mut *state;
        let Some(task) = tasks.get_mut(id) else {
            return;
        };
        if !task.background {
            tasks.remove(id);
            return;
        }
        let ShellTerminal {
            code,
            killed,
            duration_ms,
            output_bytes,
            output_path,
            preview,
        } = terminal;
        let (state, result) = match killed {
            Some(reason) => {
                if reason == "cancelled" {
                    task.observed = true;
                }
                let result = self.mask(redactor.as_deref(), &reason).and_then(|reason| {
                    Ok(BackgroundShellResult::Killed {
                        reason,
                        duration_ms,
                        output_bytes,
                        preview: self.mask(redactor.as_deref(), &preview)?,
                    })
                });
                (ShellTaskState::Killed { reason }, result)
            }
            None => {
                let result = self.mask(redactor.as_deref(), &preview).map(|preview| {
                    BackgroundShellResult::Exited {
                        code,
                        duration_ms,
                        output_bytes,
                        preview,
                    }
                });
                (ShellTaskState::Exited { code }, result)
            }
        };
        let committed = self.record_end(id, task.branch.take(), result);
        task.state = state.clone();
        task.changed.notify_waiters();
        if !committed {
            return;
        }
        self.deliver(SessionShellOutcome {
            task_id: id.to_owned(),
            command: task.command.clone(),
            state,
            duration_ms,
            output_bytes,
            output_path: output_path.map(|path| path.to_string_lossy().into_owned()),
            preview,
        });
    }

    fn output(&self, id: &str, offset: u64, max_bytes: usize) -> Result<ShellOutputChunk> {
        let mut state = self.0.state.lock().expect("shell tasks poisoned");
        let task = state
            .tasks
            .get_mut(id)
            .filter(|task| task.background)
            .ok_or_else(|| anyhow!("unknown background task: {id}"))?;
        let chunk = task.handle.output(task.state.clone(), offset, max_bytes)?;
        if task.state.is_terminal() {
            task.observed = true;
        }
        Ok(chunk)
    }

    async fn wait(
        &self,
        id: &str,
        timeout: std::time::Duration,
        max_bytes: usize,
    ) -> Result<ShellOutputChunk> {
        let wait = {
            let mut state = self.0.state.lock().expect("shell tasks poisoned");
            let task = state
                .tasks
                .get_mut(id)
                .filter(|task| task.background)
                .ok_or_else(|| anyhow!("unknown background task: {id}"))?;
            task.waiters += 1;
            Wait {
                tasks: self,
                id,
                changed: Arc::clone(&task.changed),
            }
        };
        let notified = wait.changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let running = self
            .0
            .state
            .lock()
            .expect("shell tasks poisoned")
            .tasks
            .get(id)
            .is_some_and(|task| !task.state.is_terminal());
        if running {
            let _ = tokio::time::timeout(timeout, notified).await;
        }
        self.output(id, 0, max_bytes)
    }

    fn cancel(&self, id: &str) -> bool {
        self.stop(id, false)
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/session/tasks/model_shell/model_shell_tests.rs"]
mod tests;
