use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, ensure};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::event_store::TranscriptEvent;
use crate::session::SessionTransportEvent;
use crate::session::TranscriptRecorder;
use crate::session::navigation::Fork;
use crate::session::redact::Redactor;
use crate::session::runner::SessionTransportEventSender;
use crate::tool::command::{ShellProcess, ShellResult};

use crate::session::engine::{SessionEngineCommand, SessionEngineControl};

pub(in crate::session) struct UserShells {
    redactor: watch::Sender<Option<Arc<Redactor>>>,
    running: HashMap<String, RunningShell>,
}

struct RunningShell {
    cancel: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl UserShells {
    pub(in crate::session) fn new(redactor: Option<Arc<Redactor>>) -> Self {
        Self {
            redactor: watch::channel(redactor).0,
            running: HashMap::new(),
        }
    }

    pub(in crate::session) fn set_redactor(&self, redactor: Option<Arc<Redactor>>) {
        self.redactor.send_replace(redactor);
    }

    pub(in crate::session) fn accept(
        &mut self,
        id: String,
        command: String,
        reply: Option<oneshot::Sender<Result<()>>>,
        root: &Path,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        events: &SessionTransportEventSender,
        controls: &mpsc::UnboundedSender<SessionEngineControl>,
        session_id: String,
    ) -> Option<(String, u64)> {
        match self.start(id.clone(), command, root, transcript, events, controls) {
            Ok(checkout) => {
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(()));
                }
                checkout
            }
            Err(error) => {
                if let Some(reply) = reply {
                    let _ = reply.send(Err(error));
                } else {
                    let _ = events.send(SessionTransportEvent::UserShellRejected {
                        id,
                        session_id,
                        error: error.to_string(),
                    });
                }
                None
            }
        }
    }

    fn start(
        &mut self,
        id: String,
        command: String,
        root: &Path,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        events: &SessionTransportEventSender,
        controls: &mpsc::UnboundedSender<SessionEngineControl>,
    ) -> Result<Option<(String, u64)>> {
        ensure!(!id.trim().is_empty(), "shell request id is empty");
        ensure!(!command.trim().is_empty(), "shell command is empty");
        ensure!(
            !self.running.contains_key(&id),
            "shell request {id} already exists"
        );
        let session_id = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?
            .session_id()
            .to_owned();
        let command = crate::session::redact::restore_session_text(&session_id, &command);
        let redactor = self.redactor.subscribe();
        let stored_command = mask_text(redactor.borrow().as_deref(), &session_id, &command)?;
        let (sequence, branch_id, checkout) = {
            let mut recorder = transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            let before = recorder.records().len();
            let sequence = if let Some(fork) = Fork::at_cursor(&recorder)? {
                fork.commit(
                    &mut recorder,
                    [TranscriptEvent::UserShellStarted {
                        id: id.clone(),
                        command: stored_command.clone(),
                    }],
                )?
            } else {
                let branch = recorder.current_context_branch_id().map(str::to_owned);
                recorder
                    .record_user_shell_started(id.clone(), stored_command.clone(), branch)?
                    .sequence
            };
            (
                sequence,
                recorder.current_context_branch_id().map(str::to_owned),
                crate::projection::latest_checkout(&recorder.records()[before..])
                    .map(|(id, sequence)| (id.to_owned(), sequence)),
            )
        };
        let (start, process) = oneshot::channel::<Result<ShellProcess>>();
        let (cancel, receiver) = oneshot::channel();
        let transcript = Arc::clone(transcript);
        let started = SessionTransportEvent::UserShellStarted {
            id: id.clone(),
            session_id: session_id.clone(),
            command: command.clone(),
            sequence,
        };
        let output = events.clone();
        let controls = controls.clone();
        let task_id = id.clone();
        let task = tokio::spawn(async move {
            let Ok(process) = process.await else { return };
            let events = output;
            let mut emit = |stream, chunk| {
                let _ = events.send(SessionTransportEvent::UserShellOutput {
                    id: task_id.clone(),
                    session_id: session_id.clone(),
                    stream,
                    chunk,
                });
                Ok(())
            };
            let result = match process {
                Ok(process) => process.run(receiver, &mut emit).await,
                Err(error) => Err(error),
            }
            .map_err(|error| error.to_string());
            let active = redactor.borrow().clone();
            let recorded =
                mask_result(active.as_deref(), &session_id, &result).and_then(|stored| {
                    let mut recorder = transcript
                        .lock()
                        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                    recorder.record_user_shell_finished(
                        task_id.clone(),
                        stored_command,
                        stored,
                        branch_id,
                    )
                });
            if let Err(error) = recorded {
                let _ = events.send(SessionTransportEvent::Error(
                    crate::session::ErrorEvent::new(format!(
                        "failed to record user shell completion: {error}"
                    )),
                ));
            }
            let _ = controls.send(SessionEngineControl::Command(
                SessionEngineCommand::UserShellFinished {
                    session_id: session_id.clone(),
                    id: task_id.clone(),
                },
            ));
            let _ = events.send(SessionTransportEvent::UserShellFinished {
                id: task_id,
                session_id,
                result,
            });
        });
        self.running.insert(
            id,
            RunningShell {
                cancel: Some(cancel),
                task,
            },
        );
        let _ = events.send(started);
        let _ = start.send(ShellProcess::spawn(&command, root));
        Ok(checkout)
    }

    pub(in crate::session) fn cancel(&mut self, id: &str) -> Result<()> {
        let running = self
            .running
            .get_mut(id)
            .ok_or_else(|| anyhow!("unknown shell request {id}"))?;
        if let Some(cancel) = running.cancel.take() {
            let _ = cancel.send(());
        }
        Ok(())
    }

    pub(in crate::session) async fn finish(&mut self, id: &str) -> Result<()> {
        if let Some(mut running) = self.running.remove(id) {
            (&mut running.task).await?;
        }
        Ok(())
    }

    pub(in crate::session) async fn shutdown(&mut self) -> Result<()> {
        for running in self.running.values_mut() {
            if let Some(cancel) = running.cancel.take() {
                let _ = cancel.send(());
            }
        }
        let mut failure = None;
        for (_, mut running) in self.running.drain() {
            if let Err(error) = (&mut running.task).await {
                failure.get_or_insert(error);
            }
        }
        match failure {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
}

impl Drop for RunningShell {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn mask_text(redactor: Option<&Redactor>, session_id: &str, text: &str) -> Result<String> {
    match redactor {
        Some(redactor) => crate::session::redact::mask_text(redactor, Some(session_id), text),
        None => Ok(text.to_string()),
    }
}

fn mask_result(
    redactor: Option<&Redactor>,
    session_id: &str,
    result: &std::result::Result<ShellResult, String>,
) -> Result<std::result::Result<ShellResult, String>> {
    let mut result = result.clone();
    match &mut result {
        Ok(output) => {
            output.stdout.text = mask_text(redactor, session_id, &output.stdout.text)?;
            output.stderr.text = mask_text(redactor, session_id, &output.stderr.text)?;
        }
        Err(error) => *error = mask_text(redactor, session_id, error)?,
    }
    Ok(result)
}
