use super::control::{
    ManualCompactionNavigation, ManualCompactionOperation, SessionEngineCommand,
    SessionEngineControl, reject_busy, select_manual_compaction_operation,
};
use super::rehydrate_agent_from_transcript;
use crate::agent::{Agent, AgentEvent, ManualCompactionOutcome};
use crate::runtime_context::RuntimeActiveContext;
use crate::session::child_view::ChildView;
use crate::session::journal::persist_agent_event;
use crate::session::runner::SessionTransportEventSender;
use crate::session::{
    ErrorEvent, ErrorId, RuntimeContextDisposition, RuntimeContextUpdatedEvent,
    SessionTransportEvent, TokenUsageEvent, TranscriptRecorder, TurnOutcome,
};
use anyhow::{Result, anyhow};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

struct Progress<'a> {
    transcript: &'a Arc<Mutex<TranscriptRecorder>>,
    events: &'a SessionTransportEventSender,
    committed: bool,
}

impl Progress<'_> {
    fn apply(&mut self, event: AgentEvent) -> Result<()> {
        let update = match event {
            AgentEvent::ContextCompactionStarted { .. } => SessionTransportEvent::CompactionStarted,
            AgentEvent::ContextCompactionNoProgress(progress) => {
                SessionTransportEvent::CompactionNoProgress {
                    blockers: progress
                        .blockers
                        .into_iter()
                        .map(|blocker| blocker.label().to_owned())
                        .collect(),
                }
            }
            AgentEvent::ContextCompactionFailed { .. } => SessionTransportEvent::CompactionFailed,
            event @ (AgentEvent::HistoryPublished { .. }
            | AgentEvent::HistoryApplied { .. }
            | AgentEvent::ContextCompacted(_)) => {
                let mut recorder = self
                    .transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                persist_agent_event(&mut recorder, &event)?;
                drop(recorder);
                let summary = match event {
                    AgentEvent::HistoryPublished { .. } => return Ok(()),
                    AgentEvent::ContextCompacted(compacted) => Some(compacted.summary),
                    _ => None,
                };
                self.committed = true;
                SessionTransportEvent::CompactionCommitted { summary }
            }
            AgentEvent::ContextCompactionDelta { delta } => {
                SessionTransportEvent::CompactionPreviewDelta { delta }
            }
            _ => return Ok(()),
        };
        let _ = self.events.send(update);
        Ok(())
    }

    fn refresh(&self, agent: Option<&Agent>, interrupted: bool) {
        let report = |subject: &str, error: anyhow::Error| {
            let event = if interrupted {
                ErrorEvent::new(format!(
                    "failed to refresh committed compacted {subject}: {error}"
                ))
            } else {
                record_error(
                    self.transcript,
                    format!("failed to refresh compacted {subject}: {error}"),
                )
            };
            let _ = self.events.send(SessionTransportEvent::Error(event));
        };
        if let Some(agent) = agent {
            match token_usage(agent) {
                Ok(usage) => {
                    let _ = self
                        .events
                        .send(SessionTransportEvent::SessionTokenUsage(usage));
                }
                Err(error) => report("token usage", error),
            }
        }
        match current_runtime_context(self.transcript) {
            Ok(context) => {
                let _ = self
                    .events
                    .send(SessionTransportEvent::RuntimeContextUpdated(
                        RuntimeContextUpdatedEvent {
                            context,
                            disposition: RuntimeContextDisposition::Advance,
                        },
                    ));
            }
            Err(error) => report("context", error),
        }
    }
}

pub(super) async fn run(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    events: &SessionTransportEventSender,
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
    view: &mut ChildView,
) -> bool {
    if !agent.has_runtime_snapshot_provider() {
        crate::session::startup::configure_agent_runtime_snapshot_provider(agent, transcript);
    }
    let mut progress = Progress {
        transcript,
        events,
        committed: false,
    };
    let result = {
        let compact = agent.compact_session_stream_async(
            |event| std::future::ready(progress.apply(event)),
            || Ok(()),
        );
        tokio::pin!(compact);
        loop {
            let operation = tokio::select! {
                biased;
                operation = select_manual_compaction_operation(
                    control_rx,
                    deferred_commands,
                    compact.as_mut(),
                ) => operation,
                _ = view.refresh_when_due() => continue,
            };
            match operation {
                ManualCompactionOperation::Rejected(command) => reject_busy(command, events, true),
                ManualCompactionOperation::Withdrawal(request, removed) => {
                    request.complete(removed, events)
                }
                ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewChild {
                    navigation,
                    anchor_child_session_id,
                }) => view.child(navigation, anchor_child_session_id.as_deref()),
                ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewParent) => {
                    view.parent()
                }
                terminal => break terminal,
            }
        }
    };
    let shutdown = matches!(result, ManualCompactionOperation::Shutdown);
    let outcome = match result {
        ManualCompactionOperation::Interrupted | ManualCompactionOperation::Shutdown => {
            if let Some(historian) = &agent.historian_runtime {
                historian.cancel();
            }
            let rehydrated = match rehydrate_agent_from_transcript(agent, transcript) {
                Ok(()) => true,
                Err(error) => {
                    let _ = events.send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                        "failed to restore cancelled compaction context: {error}"
                    ))));
                    false
                }
            };
            if progress.committed {
                progress.refresh(rehydrated.then_some(&*agent), true);
            } else {
                let _ = events.send(SessionTransportEvent::CompactionCancelled);
            }
            if shutdown {
                TurnOutcome::Aborted
            } else {
                TurnOutcome::Interrupted
            }
        }
        ManualCompactionOperation::Completed(Ok(outcome)) => {
            if matches!(outcome, ManualCompactionOutcome::Compacted { .. }) {
                progress.refresh(Some(agent), false);
            }
            TurnOutcome::Completed
        }
        ManualCompactionOperation::Completed(Err(error)) => {
            let event = record_failure(transcript, error.to_string());
            let _ = events.send(SessionTransportEvent::Error(event));
            TurnOutcome::Failed
        }
        ManualCompactionOperation::Navigation(_)
        | ManualCompactionOperation::Withdrawal(..)
        | ManualCompactionOperation::Rejected(_) => {
            unreachable!("immediate commands are serviced while compaction stays pinned")
        }
    };
    let _ = events.send(SessionTransportEvent::TurnFinished { outcome });
    shutdown
}

fn current_runtime_context(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
) -> Result<RuntimeActiveContext> {
    let (session_id, records, branch_id) = {
        let recorder = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        (
            recorder.session_id().to_string(),
            recorder.records().to_vec(),
            recorder
                .current_context_branch_id()
                .unwrap_or(crate::event_store::ROOT_CONTEXT_BRANCH_ID)
                .to_string(),
        )
    };
    crate::projection::project_runtime_active_context(
        &session_id,
        &records,
        crate::projection::SessionContextCursor {
            branch_id: Some(branch_id),
            leaf_sequence: None,
        },
    )
}

fn record_error(transcript: &Arc<Mutex<TranscriptRecorder>>, message: String) -> ErrorEvent {
    let message = match transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))
        .and_then(|mut recorder| recorder.record_error(message.clone()))
    {
        Ok(()) => message,
        Err(error) => {
            format!("{message} (additionally failed to record transcript error: {error})")
        }
    };
    ErrorEvent::new(message)
}

fn record_failure(transcript: &Arc<Mutex<TranscriptRecorder>>, error: String) -> ErrorEvent {
    let message = format!("failed to compact context: {error}");
    let mut event = record_error(transcript, message.clone());
    if event.message != message {
        event.details = Some(std::mem::replace(&mut event.message, message));
    }
    event
        .with_message_id(ErrorId::ManualCompactionFailed)
        .with_args([("error", error)])
}

fn token_usage(agent: &Agent) -> Result<TokenUsageEvent> {
    let usage = agent.session_token_usage()?;
    Ok(TokenUsageEvent::with_breakdown(
        usage.used_tokens,
        usage.context_window_tokens,
        usage.input_tokens,
        0,
        0,
    ))
}
