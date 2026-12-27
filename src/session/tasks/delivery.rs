use super::{SessionShellOutcome, SessionShellTasks};
use crate::agent::Agent;
use crate::event_store::TranscriptEvent;
use crate::session::runner::SessionTransportEventSender;
use crate::session::scheduler::TurnUpdates;
use crate::session::subagent::{SubagentJob, SubagentPool, SubagentStatus};
use crate::session::{AgentRunner, SessionEvent, SessionTransportEvent, TranscriptRecorder};
use anyhow::{Result, anyhow};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(in crate::session) struct Deliveries {
    pending: VecDeque<BackgroundCompletion>,
    delivered: HashSet<String>,
    dropped_notices: HashSet<String>,
    interrupted_revision: Option<u64>,
}

impl Deliveries {
    pub(in crate::session) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(in crate::session) fn push(&mut self, completion: BackgroundCompletion) {
        self.pending.push_back(completion);
    }

    pub(in crate::session) fn discard(&mut self, shells: &SessionShellTasks) {
        self.pending.clear();
        shells.close_deliveries();
    }

    pub(in crate::session) fn interrupt(&mut self, shells: &SessionShellTasks, revision: u64) {
        self.discard(shells);
        self.interrupted_revision = Some(revision);
    }

    pub(in crate::session) fn start(
        &mut self,
        completion: BackgroundCompletion,
        runner: &AgentRunner,
        agent: &mut Agent,
    ) -> Result<()> {
        if let Some(run_id) = completion.start(runner, agent)? {
            self.delivered.insert(run_id);
        }
        Ok(())
    }

    pub(in crate::session) fn subagent(
        &self,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        pool: &SubagentPool,
        parent: &str,
        generation: Option<u64>,
        launch_revision: u64,
        result: Result<crate::session::subagent::SubagentRunSummary, String>,
    ) -> Option<BackgroundCompletion> {
        if generation != pool.swarm_generation(parent)
            || !should_deliver_subagent_completion(transcript, pool, parent, &result)
            || result
                .as_ref()
                .is_ok_and(|summary| self.delivered.contains(&summary.run_id))
            || delivery_superseded(transcript, launch_revision, self.interrupted_revision)
        {
            return None;
        }
        Some(BackgroundCompletion::Subagent(result))
    }

    pub(in crate::session) fn next(
        &mut self,
        model_shells: &SessionShellTasks,
        subagents: &SubagentPool,
    ) -> Option<BackgroundCompletion> {
        while let Some(completion) = self.pending.pop_front() {
            match &completion {
                BackgroundCompletion::Shell(outcome) if !model_shells.should_deliver(outcome) => {
                    continue;
                }
                BackgroundCompletion::Subagent(Ok(result))
                    if subagents.is_foregrounded(&result.run_id)
                        || self.delivered.contains(&result.run_id) =>
                {
                    continue;
                }
                _ => return Some(completion),
            }
        }
        None
    }

    pub(in crate::session) fn deliver(
        &mut self,
        model_shells: &SessionShellTasks,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        subagents: &SubagentPool,
        redactor: Option<&crate::session::redact::Redactor>,
        updates: &Mutex<TurnUpdates>,
    ) -> Result<()> {
        while let Some(completion) = self.next(model_shells, subagents) {
            let (mut text, source) = completion.message();
            if let Some(redactor) = redactor {
                let session_id = transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?
                    .session_id()
                    .to_owned();
                text = crate::session::redact::mask_text(redactor, Some(&session_id), &text)?;
            }
            transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?
                .record_internal_continuation(text, source)?;
            let result = match completion {
                BackgroundCompletion::Subagent(Ok(result)) => {
                    self.delivered.insert(result.run_id.clone());
                    Some(result)
                }
                BackgroundCompletion::Subagent(Err(_)) => None,
                BackgroundCompletion::Shell(_) => None,
            };
            updates
                .lock()
                .map_err(|_| anyhow!("turn continuation queue poisoned"))?
                .deliver(result);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) enum BackgroundCompletion {
    Shell(SessionShellOutcome),
    Subagent(Result<crate::session::subagent::SubagentRunSummary, String>),
}

impl BackgroundCompletion {
    fn message(&self) -> (String, crate::event_store::InternalContinuationSource) {
        use crate::event_store::InternalContinuationSource;
        match self {
            Self::Shell(outcome) => (
                format_background_shell_completion(outcome),
                InternalContinuationSource::ShellCompletion,
            ),
            Self::Subagent(result) => {
                let text = match result {
                    Ok(result) => format_background_subagent_completion(result),
                    Err(error) => format!(
                        "A background subagent failed before producing a structured result.\n\n{error}\n\nContinue the user's task and account for this failure."
                    ),
                };
                (text, InternalContinuationSource::SubagentCompletion)
            }
        }
    }

    fn run_id(&self) -> Option<&str> {
        match self {
            Self::Shell(_) => None,
            Self::Subagent(Ok(result)) => Some(&result.run_id),
            Self::Subagent(Err(_)) => None,
        }
    }

    pub(in crate::session) fn start(
        self,
        runner: &AgentRunner,
        agent: &mut Agent,
    ) -> Result<Option<String>> {
        let (text, source) = self.message();
        runner.start_background_turn(agent, text, source)?;
        if let Self::Subagent(Ok(result)) = &self {
            agent.install_background_subagent_result(result)?;
        }
        Ok(self.run_id().map(str::to_owned))
    }
}

fn emit_child_terminal(session_transport_tx: &SessionTransportEventSender, child_session_id: &str) {
    let _ = session_transport_tx.send(SessionTransportEvent::ChildSessionEvent {
        child_session_id: child_session_id.to_string(),
        agent_name: None,
        parent_tool_call_id: None,
        event: SessionEvent::Interrupted,
    });
}

/// Emits the child-scope terminal for a run whose executor was dropped by cancellation or timeout.
pub(crate) fn emit_dropped_child_terminal(
    session_transport_tx: &SessionTransportEventSender,
    summary: &crate::session::subagent::SubagentRunSummary,
) {
    if matches!(
        summary.status,
        SubagentStatus::Cancelled | SubagentStatus::TimedOut
    ) {
        emit_child_terminal(session_transport_tx, &summary.child_session_id);
    }
}

/// Emits a child-scope terminal for every run whose executor was dropped before publishing one.
pub(in crate::session) fn emit_dropped_child_terminals(
    session_transport_tx: &SessionTransportEventSender,
    subagent_runtime: &SubagentPool,
    runs: &[SubagentJob],
    deliveries: &mut Deliveries,
) {
    if subagent_runtime.manages_sessions() {
        return;
    }
    for run in runs {
        // The historian runtime publishes its own terminal.
        if run.agent_name == "historian" {
            continue;
        }
        let dropped = subagent_runtime
            .completed_result(&run.run_id)
            .is_some_and(|summary| {
                matches!(
                    summary.status,
                    SubagentStatus::Cancelled | SubagentStatus::TimedOut
                )
            });
        if dropped && deliveries.dropped_notices.insert(run.run_id.clone()) {
            emit_child_terminal(session_transport_tx, &run.child_session_id);
        }
    }
}

fn delivery_superseded(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    launch_revision: u64,
    interrupted_revision: Option<u64>,
) -> bool {
    if interrupted_revision.is_some_and(|revision| launch_revision <= revision) {
        return true;
    }
    let recorder = transcript.lock().unwrap_or_else(|error| error.into_inner());
    recorder
        .records()
        .iter()
        .rev()
        .take_while(|record| record.sequence > launch_revision)
        .any(|record| matches!(record.event, TranscriptEvent::HistoryNavigation { .. }))
}

pub(crate) fn publish_background_completion(
    events: &SessionTransportEventSender,
    parent_session_id: &str,
    parent_tool_call_id: Option<String>,
    summary: &crate::session::subagent::SubagentRunSummary,
    managed: bool,
) {
    let _ = events.send(SessionTransportEvent::BackgroundSubagentCompleted {
        parent_session_id: parent_session_id.to_owned(),
        parent_tool_call_id,
        result: summary.clone(),
    });
    if !managed {
        emit_dropped_child_terminal(events, summary);
    }
}

pub(crate) fn should_deliver_subagent_completion(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    subagent_runtime: &SubagentPool,
    parent_session_id: &str,
    result: &Result<crate::session::subagent::SubagentRunSummary, String>,
) -> bool {
    let Ok(summary) = result else {
        return !subagent_runtime.member_scope_stopped(parent_session_id);
    };
    summary.status != SubagentStatus::Cancelled
        && !subagent_runtime.member_scope_stopped(parent_session_id)
        && !subagent_runtime.member_scope_stopped(&summary.child_session_id)
        && !subagent_runtime.is_foregrounded(&summary.run_id)
        && transcript
            .lock()
            .is_ok_and(|recorder| recorder.session_id() == parent_session_id)
}

fn format_background_shell_completion(outcome: &SessionShellOutcome) -> String {
    use crate::tool::background::ShellTaskState;
    let state = match &outcome.state {
        ShellTaskState::Running => "running".to_string(),
        ShellTaskState::Exited { code } => format!(
            "exited (code {})",
            code.map(|code| code.to_string())
                .unwrap_or_else(|| "none".to_string())
        ),
        ShellTaskState::Killed { reason } => format!("killed ({reason})"),
    };
    format!(
        "A background shell command reached a terminal state.\n\ntask_id: {}\ncommand: {}\nstate: {}\nduration_ms: {}\noutput_bytes: {}\noutput_path: {}\n\n{}\n\nContinue the user's task using this result. Do not repeat work already completed.",
        outcome.task_id,
        outcome.command,
        state,
        outcome.duration_ms,
        outcome.output_bytes,
        outcome.output_path.as_deref().unwrap_or("none"),
        outcome.preview,
    )
}

pub(crate) fn format_background_subagent_completion(
    result: &crate::session::subagent::SubagentRunSummary,
) -> String {
    if let Some(text) = result.model_text() {
        return format!(
            "A background subagent has completed.\n\n{text}\n\nContinue the user's task using this result. Do not repeat work already completed."
        );
    }
    let structured = serde_json::to_string_pretty(&result.structured_result)
        .unwrap_or_else(|_| result.summary.clone());
    format!(
        "A background subagent has completed.\n\nagent: {}\nrun_id: {}\nchild_session_id: {}\nstatus: {}\nfailure_kind: {}\n\n{}\n\nContinue the user's task using this result. Do not repeat work already completed.",
        result.agent_name,
        result.run_id,
        result.child_session_id,
        result.status.as_str(),
        result
            .failure_kind
            .map(|kind| kind.as_str())
            .unwrap_or("none"),
        structured
    )
}
