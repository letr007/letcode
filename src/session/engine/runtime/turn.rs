use super::{Runtime, forward_title};
use crate::configuration::SubmitWhileRunning;
use crate::projection::user_content::UserMessageSubmission;
use crate::session::engine::control::{
    ActiveSessionOperation, SessionEngineCommand, forward_queued_runner_events, rename_during_turn,
};
use crate::session::interrupt::{
    InterruptRequest, close_failed_turn, derive_interrupt_request, record_interrupt_transcript,
};
use crate::session::restore::rehydrate_agent_from_transcript;
use crate::session::scheduler::{BoundaryRequest, TurnBoundaries, TurnUpdates};
use crate::session::subscription::SessionTransportEventSender;
use crate::session::tasks::delivery::{BackgroundCompletion, emit_dropped_child_terminals};
use crate::session::{
    ErrorEvent, RuntimeContextDisposition, RuntimeContextUpdatedEvent, SessionCommand,
    SessionTransportEvent, TurnOutcome,
};
use anyhow::{Result, anyhow};
use futures_util::future::BoxFuture;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};

enum Step {
    Boundary(BoundaryRequest),
    Finished(Result<String>),
}

enum End {
    Finished(Result<()>),
    Interrupted {
        request: InterruptRequest,
        shutdown: bool,
    },
}

impl Runtime {
    pub(super) fn fail_member_messages(&self, failure: &str) {
        if let Ok(recorder) = self.transcript.lock() {
            let root = recorder.session_id().to_string();
            drop(recorder);
            self.subagents
                .fail_member_messages(&root, &root, failure, false);
        }
    }

    fn publish_context(&self) -> Result<()> {
        let context = self.agent.runtime_context()?;
        let _ = self
            .events
            .send(SessionTransportEvent::RuntimeContextUpdated(
                RuntimeContextUpdatedEvent {
                    context,
                    disposition: RuntimeContextDisposition::Advance,
                },
            ));
        Ok(())
    }

    fn finish_interrupt(&mut self, request: InterruptRequest) -> Result<()> {
        self.deliveries
            .interrupt(&self.model_shells, request.transcript_revision);
        record_interrupt_transcript(&self.transcript, &request)
            .map_err(|error| anyhow!("failed to record interrupt transcript: {error}"))?;
        rehydrate_agent_from_transcript(&mut self.agent, &self.transcript)
            .map_err(|error| anyhow!("failed to restore interrupted session context: {error}"))?;
        self.publish_context()
            .map_err(|error| anyhow!("failed to emit interrupted runtime context: {error}"))?;
        emit_dropped_child_terminals(
            &self.events,
            &self.subagents,
            &request.active_runs,
            &mut self.deliveries,
        );
        Ok(())
    }

    fn finish_failure(&mut self, error: anyhow::Error) -> Result<()> {
        self.fail_member_messages(&error.to_string());
        if self.agent.has_incomplete_tool_call_groups() {
            tracing::warn!(%error,"failed turn left unfinished tool calls; closing the turn");
            close_failed_turn(&mut self.agent, &self.transcript, &self.subagents)
                .map_err(|error| anyhow!("failed to close the failed turn: {error}"))?;
            self.publish_context().map_err(|error| {
                anyhow!("failed to emit context after the failed turn: {error}")
            })?;
        } else {
            let request = derive_interrupt_request(&self.transcript, &self.subagents)?;
            crate::session::interrupt::record_interrupted_turn(&self.transcript, &request, true)
                .map_err(|error| {
                    anyhow!("failed to finalize the failed turn transcript: {error}")
                })?;
        }
        Ok(())
    }

    pub(super) async fn run_turn(
        &mut self,
        prompt: UserMessageSubmission,
        continuation: Option<BackgroundCompletion>,
    ) -> Result<ControlFlow<()>> {
        let turn_updates = Mutex::new(TurnUpdates::default());
        let (boundaries, mut boundary_rx) = TurnBoundaries::channel(self.deliveries.has_pending());
        let interruptible = boundaries.clone();
        let (sleep_wake, wake_rx) = tokio::sync::watch::channel(false);
        self.agent.sleep_wake = Some(wake_rx);
        let (runner_event_tx, mut runner_event_rx) = SessionTransportEventSender::channel();
        let completion_events = Arc::new(Mutex::new(runner_event_tx.clone()));
        let runner = self
            .runner(runner_event_tx, Some(completion_events.clone()))
            .with_session_title_event_sender(self.titles.clone());
        let historian_control = self.agent.historian_runtime.clone();
        let turn_redactor = self.agent.redactor();
        let active_submission_id = prompt.id.clone();

        let end = {
            let run: BoxFuture<'_, Result<String>> = if let Some(completion) = continuation {
                match self.deliveries.start(completion, &runner, &mut self.agent) {
                    Ok(()) => Box::pin(runner.run_background_continuation(
                        &mut self.agent,
                        &turn_updates,
                        Some(boundaries),
                    )),
                    Err(error) => Box::pin(std::future::ready(Err(error))),
                }
            } else {
                Box::pin(runner.run_prompt_with_continuations(
                    &mut self.agent,
                    prompt,
                    &turn_updates,
                    Some(boundaries),
                ))
            };
            let run = self.mcp.drive(&self.events, run);
            tokio::pin!(run);
            loop {
                let operation = {
                    let step = async {
                        tokio::select! {
                            biased;
                            Some(request) = boundary_rx.recv() => Step::Boundary(request),
                            result = run.as_mut() => Step::Finished(result),
                        }
                    };
                    tokio::pin!(step);
                    tokio::select! {
                        Some(event) = self.title_rx.recv() => {
                            if let Err(error) = forward_title(&self.peer, &self.events, event) {
                                break Err(error);
                            }
                            continue;
                        }
                        _ = self.child_view.refresh_when_due() => continue,
                        operation = self.commands.next_active(step.as_mut(), Some(&mut runner_event_rx)) => operation,
                    }
                };
                let operation = match operation {
                    ActiveSessionOperation::Command(SessionEngineCommand::CancelPrompt(id))
                        if id == active_submission_id =>
                    {
                        ActiveSessionOperation::Interrupted
                    }
                    operation => operation,
                };
                match operation {
                    outcome @ (ActiveSessionOperation::Interrupted
                    | ActiveSessionOperation::Shutdown) => {
                        let shutdown = matches!(outcome, ActiveSessionOperation::Shutdown);
                        if let Some(historian) = &historian_control {
                            historian.cancel();
                        }

                        let request =
                            match derive_interrupt_request(&self.transcript, &self.subagents) {
                                Ok(request) => request,
                                Err(error) => {
                                    break Err(anyhow!(
                                        "failed to derive interrupt transcript plan: {error}"
                                    ));
                                }
                            };

                        if shutdown {
                            self.subagents.close_swarm_sessions();
                            self.model_shells.cancel_all();
                        }
                        if interruptible.interrupt()
                            && let Err(error) = run.as_mut().await
                        {
                            let _ =
                                self.events
                                    .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                                        "failed to finish interrupted tools: {error:#}"
                                    ))));
                        }

                        break Ok(End::Interrupted { request, shutdown });
                    }
                    ActiveSessionOperation::RunnerEvent(SessionTransportEvent::Done) => continue,
                    ActiveSessionOperation::RunnerEvent(event) => {
                        let _ = self.events.send(event);
                        continue;
                    }
                    ActiveSessionOperation::Completed(Step::Boundary(request)) => {
                        request.respond(
                            self.config.submit_while_running,
                            self.commands.input_waiting(),
                            || {
                                self.deliveries.deliver(
                                    &self.model_shells,
                                    &self.transcript,
                                    &self.subagents,
                                    turn_redactor.as_deref(),
                                    &turn_updates,
                                )
                            },
                        );
                    }

                    ActiveSessionOperation::Completed(Step::Finished(result)) => {
                        break Ok(End::Finished(result.map(|_| ())));
                    }
                    ActiveSessionOperation::Command(command) => match command {
                        SessionEngineCommand::CancelPrompt(id) => {
                            self.commands.cancel_prompt(id, &self.events);
                        }
                        SessionEngineCommand::RunShell { id, command, reply } => {
                            self.user_shells.accept(
                                id,
                                command,
                                reply,
                                self.workspace.root(),
                                &self.transcript,
                                &self.events,
                                &self.control_tx,
                                self.lease.0.handle().id().to_owned(),
                            );
                        }
                        SessionEngineCommand::Request(SessionCommand::CancelShell { id }) => {
                            if let Err(error) = self.user_shells.cancel(&id) {
                                let _ = self.events.send(SessionTransportEvent::Error(
                                    ErrorEvent::new(error.to_string()),
                                ));
                            }
                        }
                        SessionEngineCommand::UserShellFinished { session_id, id } => {
                            let current = self
                                .transcript
                                .lock()
                                .map(|recorder| recorder.session_id() == session_id)
                                .unwrap_or(false);
                            if current {
                                if let Err(error) = self.user_shells.finish(&id).await {
                                    let _ = self.events.send(SessionTransportEvent::Error(
                                        ErrorEvent::new(error.to_string()),
                                    ));
                                }
                                match turn_updates.lock() {
                                    Ok(mut updates) => updates.user_shell = true,
                                    Err(_) => {
                                        let _ = self.events.send(SessionTransportEvent::Error(
                                            ErrorEvent::new("turn continuation queue poisoned"),
                                        ));
                                    }
                                }
                            }
                        }
                        SessionEngineCommand::Request(SessionCommand::ViewChild {
                            navigation,
                            anchor_child_session_id,
                        }) => {
                            self.child_view
                                .child(navigation, anchor_child_session_id.as_deref());
                        }
                        SessionEngineCommand::Request(SessionCommand::ViewParent) => {
                            self.child_view.parent()
                        }
                        SessionEngineCommand::BackgroundSubagentCompleted {
                            generation,
                            launch_revision,
                            parent_session_id,
                            result,
                        } => {
                            forward_queued_runner_events(&mut runner_event_rx, &self.events);
                            if let Some(completion) = self.deliveries.subagent(
                                &self.transcript,
                                &self.subagents,
                                &parent_session_id,
                                generation,
                                launch_revision,
                                result,
                            ) {
                                self.deliveries.push(completion);
                            }
                        }
                        SessionEngineCommand::BackgroundShellCompleted { outcome } => {
                            self.deliveries.push(BackgroundCompletion::Shell(outcome));
                        }
                        SessionEngineCommand::Request(SessionCommand::RenameSession(title)) => {
                            rename_during_turn(&self.transcript, &self.events, title);
                        }
                        command => self.commands.handle_active(command, &self.events),
                    },
                }
                // A completion or insert can arrive before the tool subscribes.
                let pending = self.deliveries.has_pending()
                    || (self.config.submit_while_running == SubmitWhileRunning::Insert
                        && self.commands.input_waiting());
                if *sleep_wake.borrow() != pending {
                    sleep_wake.send_replace(pending);
                }
            }
        };
        self.agent.sleep_wake = None;
        {
            let mut events = completion_events
                .lock()
                .expect("completion sender poisoned");
            forward_queued_runner_events(&mut runner_event_rx, &self.events);
            *events = self.events.clone();
        }
        let outcome = match end? {
            End::Interrupted { request, shutdown } => {
                self.finish_interrupt(request)?;
                if shutdown {
                    return Ok(ControlFlow::Break(()));
                }
                TurnOutcome::Interrupted
            }
            End::Finished(Err(error)) => {
                self.finish_failure(error)?;
                TurnOutcome::Failed
            }
            End::Finished(Ok(())) => TurnOutcome::Completed,
        };
        if turn_updates
            .into_inner()
            .map_err(|_| anyhow!("turn continuation queue poisoned"))?
            .user_shell
        {
            self.agent
                .reload_runtime_snapshot_from_provider()
                .map_err(|error| {
                    anyhow!("failed to refresh user shell context after turn: {error}")
                })?;
        }
        let _ = self
            .events
            .send(SessionTransportEvent::TurnFinished { outcome });
        Ok(ControlFlow::Continue(()))
    }
}
