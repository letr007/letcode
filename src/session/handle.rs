use super::engine::{SessionEngineCommand, SessionEngineControl};
use super::interaction::Interactions;
use super::peer::{PeerClient, PeerMessage};
use super::subscription::{Publication, SessionSubscription, SessionView};
use super::tasks::{SessionTaskKind, SessionTaskStatus, SessionTaskStopOutcome};
use super::{SessionCommand, SessionManager, SessionTransportEvent};
use crate::session::subagent::{SubagentCancelOutcome, SubagentPool};
use std::fmt;
use std::sync::{Arc, RwLock};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SessionInstanceId(u128);

impl SessionInstanceId {
    pub(super) fn new() -> Self {
        Self(super::manager::next_id())
    }
}

impl fmt::Display for SessionInstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionClosed;

impl fmt::Display for SessionClosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("session instance is closed")
    }
}

impl std::error::Error for SessionClosed {}

pub(super) struct Endpoint {
    pub manager: SessionManager,
    pub transcript: std::sync::Weak<std::sync::Mutex<super::TranscriptRecorder>>,
    pub session_id: String,
    pub instance_id: SessionInstanceId,
    pub publication: Publication,
    pub interactions: Interactions,
    pub control: mpsc::UnboundedSender<SessionEngineControl>,
    pub subagents: SubagentPool,
    pub children: super::child::ChildRegistry,
    pub shells: super::tasks::SessionShellTasks,
}

#[derive(Clone)]
pub(crate) struct SessionHandle(pub(super) Arc<Endpoint>);

impl SessionHandle {
    pub(super) fn bind_writer(&self, recorder: &mut super::TranscriptRecorder) {
        let weak = Arc::downgrade(&self.0);
        recorder.on_io_failure(move |error| {
            if let Some(endpoint) = weak.upgrade() {
                let handle = Self(endpoint);
                let _ = handle
                    .0
                    .manager
                    .stop(&handle, super::manager::CloseReason::LogFailure(error));
            }
        });
    }

    pub(crate) fn id(&self) -> &str {
        &self.0.session_id
    }

    pub(crate) fn shell_tasks(&self) -> super::tasks::SessionShellTasks {
        self.0.shells.clone()
    }

    pub(crate) fn instance_id(&self) -> SessionInstanceId {
        self.0.instance_id
    }

    pub(crate) fn subscribe(&self) -> Result<SessionSubscription, SessionClosed> {
        self.0
            .manager
            .with_active(self, |endpoint| endpoint.publication.subscribe(false))
    }

    pub(crate) fn submit(&self, command: SessionCommand) -> Result<(), SessionClosed> {
        let control = match command {
            SessionCommand::Interrupt => SessionEngineControl::Interrupt,
            command => {
                SessionEngineControl::Command(SessionEngineCommand::from_session_command(command))
            }
        };
        self.send(control)
    }

    pub(crate) fn delete_and_replace(&self) -> Result<(), SessionClosed> {
        self.send(SessionEngineControl::Command(
            SessionEngineCommand::DeleteCurrentSession,
        ))
    }

    pub(crate) fn cancel_task(
        &self,
        kind: SessionTaskKind,
        id: &str,
    ) -> Result<bool, SessionClosed> {
        let manager = &self.0.manager;
        let status =
            manager.with_active(self, |endpoint| endpoint.publication.task_status(kind, id))?;
        match status {
            None => return Ok(false),
            Some(SessionTaskStatus::Stopping) => return Ok(true),
            Some(SessionTaskStatus::Running) => {}
        }
        let outcome = match kind {
            SessionTaskKind::Subagent => match self.0.subagents.cancel_run_outcome(id) {
                SubagentCancelOutcome::Requested | SubagentCancelOutcome::AlreadyRequested => {
                    SessionTaskStopOutcome::Requested
                }
                SubagentCancelOutcome::Finished | SubagentCancelOutcome::Unknown => {
                    SessionTaskStopOutcome::Finished
                }
            },
            SessionTaskKind::Shell => {
                if self.0.shells.request_cancel(id) {
                    SessionTaskStopOutcome::Requested
                } else {
                    SessionTaskStopOutcome::Finished
                }
            }
        };
        manager.with_active(self, |endpoint| {
            endpoint.publication.publish(
                SessionTransportEvent::TaskStopChanged {
                    session_id: endpoint.session_id.clone(),
                    kind,
                    id: id.to_owned(),
                    outcome,
                },
                |_| {},
            )
        })??;
        Ok(true)
    }

    pub(crate) async fn retry_message(
        &self,
        target_entry_id: String,
        prompt: crate::projection::user_content::UserMessageSubmission,
    ) -> anyhow::Result<()> {
        self.submit_confirmed(SessionCommand::SubmitPromptFromHistory {
            target_entry_id,
            prompt,
        })
        .await
    }

    pub(crate) async fn withdraw_prompt(&self, submission_id: String) -> anyhow::Result<()> {
        self.submit_confirmed(SessionCommand::CancelQueuedPrompt(submission_id))
            .await
    }

    pub(crate) async fn start_shell(&self, id: String, command: String) -> anyhow::Result<()> {
        self.submit_confirmed(SessionCommand::RunShell { id, command })
            .await
    }

    pub(crate) async fn submit_confirmed(&self, command: SessionCommand) -> anyhow::Result<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.send(SessionEngineControl::Command(
            SessionEngineCommand::with_receipt(command, Some(tx)),
        ))?;
        rx.await.map_err(|_| SessionClosed)?
    }

    pub(crate) fn submit_prompt(
        &self,
        prompt: crate::projection::user_content::UserMessageSubmission,
    ) -> Result<bool, SessionClosed> {
        self.enqueue(SessionEngineControl::Command(
            SessionEngineCommand::Request(SessionCommand::SubmitPrompt(prompt)),
        ))
    }

    fn send(&self, control: SessionEngineControl) -> Result<(), SessionClosed> {
        self.enqueue(control).map(|_| ())
    }

    fn enqueue(&self, control: SessionEngineControl) -> Result<bool, SessionClosed> {
        self.0.manager.with_active(self, |endpoint| {
            endpoint.publication.submit(&endpoint.control, control)
        })?
    }
}

#[derive(Clone)]
pub struct SessionEngineIngress {
    manager: SessionManager,
    selected: Arc<RwLock<SessionHandle>>,
}

impl fmt::Debug for SessionEngineIngress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionEngineIngress")
            .field("instance", &self.instance_id())
            .finish()
    }
}

impl SessionEngineIngress {
    pub(super) fn new(
        session_id: String,
        manager: SessionManager,
        events: super::subscription::SessionTransportEventSender,
        publication: Publication,
        control: mpsc::UnboundedSender<SessionEngineControl>,
        subagents: SubagentPool,
        transcript: std::sync::Weak<std::sync::Mutex<super::TranscriptRecorder>>,
    ) -> Self {
        let shells = super::tasks::SessionShellTasks::new(
            session_id.clone(),
            transcript.clone(),
            events.clone(),
            control.clone(),
        );
        let interactions = Interactions::new(manager.clone(), events);
        let selected = Arc::new_cyclic(|owner| {
            RwLock::new(manager.register(Endpoint {
                manager: manager.clone(),
                transcript,
                session_id,
                instance_id: SessionInstanceId::new(),
                interactions,
                publication,
                control,
                subagents: subagents.with_owner(super::ChildOwner(owner.clone())),
                children: Default::default(),
                shells,
            }))
        });
        Self { manager, selected }
    }

    pub(crate) fn handle(&self) -> SessionHandle {
        self.selected
            .read()
            .expect("session selection poisoned")
            .clone()
    }

    pub(crate) fn manager(&self) -> &SessionManager {
        &self.manager
    }

    pub(crate) fn instance_id(&self) -> SessionInstanceId {
        self.handle().instance_id()
    }

    pub fn submit(&self, command: SessionCommand) -> Result<(), SessionClosed> {
        self.handle().submit(command)
    }

    pub(crate) async fn select_history_entry(
        &self,
        session_id: String,
        entry_id: String,
    ) -> anyhow::Result<Option<crate::projection::user_content::UserMessageContent>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.handle().send(SessionEngineControl::Command(
            SessionEngineCommand::SelectHistoryEntry {
                session_id,
                entry_id,
                reply: tx,
            },
        ))?;
        rx.await.map_err(|_| SessionClosed)?
    }

    pub fn cancel_prompt(&self, submission_id: impl Into<String>) -> Result<(), SessionClosed> {
        self.handle().send(SessionEngineControl::Command(
            SessionEngineCommand::CancelPrompt(submission_id.into()),
        ))
    }

    pub(crate) fn cancel_manual_compaction(&self) -> Result<(), SessionClosed> {
        self.send_internal(SessionEngineCommand::CancelManualCompaction)
    }

    pub fn request_interrupt(&self) -> Result<(), SessionClosed> {
        self.submit(SessionCommand::Interrupt)
    }

    pub fn shutdown(&self) -> Result<(), SessionClosed> {
        self.manager.close(&self.handle())
    }

    pub(super) fn receive_peer(&self, client: &PeerClient, message: PeerMessage) {
        let selected = self.selected.read().expect("session selection poisoned");
        if message.to == client.info().address {
            let _ = selected.send(SessionEngineControl::Command(
                SessionEngineCommand::PeerMessage(Arc::new(message)),
            ));
        }
    }

    pub(super) fn send_internal(&self, command: SessionEngineCommand) -> Result<(), SessionClosed> {
        self.selected
            .read()
            .expect("session selection poisoned")
            .send(SessionEngineControl::Command(command))
    }

    #[cfg(test)]
    pub(crate) fn submit_transitional(
        &self,
        command: SessionEngineCommand,
    ) -> Result<(), SessionClosed> {
        self.send_internal(command)
    }
}

pub(super) struct Lease(pub(super) SessionEngineIngress);

impl Lease {
    pub(super) fn is_closed(&self) -> bool {
        self.0.handle().0.publication.is_closed()
    }

    pub(super) fn interactions(&self) -> Interactions {
        self.0.handle().0.interactions.clone()
    }

    pub(super) fn replace<T>(
        &self,
        transcript: &std::sync::Mutex<super::TranscriptRecorder>,
        install: impl FnOnce() -> anyhow::Result<(SessionView, T)>,
        drain: impl FnOnce(),
    ) -> anyhow::Result<(Interactions, T)> {
        let mut current = self.0.selected.write().expect("session selection poisoned");
        let (view, installed) = install()?;
        let next = self.0.manager.replace(&current, view, drain)?;
        next.bind_writer(&mut transcript.lock().expect("transcript recorder poisoned"));
        let interactions = next.0.interactions.clone();
        *current = next;
        Ok((interactions, installed))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let handle = self.0.handle();
        self.0.manager.release(&handle);
        handle.0.shells.cancel_all();
    }
}
