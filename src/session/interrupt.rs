use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use super::restore::rehydrate_agent_from_transcript;
use crate::agent::Agent;
use crate::session::subagent::{SubagentJob, SubagentPool};
use anyhow::{Result, anyhow};

use crate::event_store::{
    BackgroundShellResult, ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord,
};
use crate::session::TranscriptRecorder;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterruptRequest {
    pub(crate) parent_tool_calls: Vec<(String, String)>,
    pub(crate) active_runs: Vec<SubagentJob>,
    pub(crate) turn_id: Option<u64>,
    pub(crate) transcript_revision: u64,
    pub(crate) branch_id: Option<String>,
}

pub(crate) fn derive_interrupt_request(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    subagent_runtime: &SubagentPool,
) -> Result<InterruptRequest> {
    let active_runs = subagent_runtime.active_jobs();
    let (transcript_revision, branch_id, turn_id, parent_tool_calls) = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?
        .interrupt_transcript_plan()?;

    Ok(InterruptRequest {
        parent_tool_calls,
        active_runs,
        turn_id,
        transcript_revision,
        branch_id,
    })
}

pub(crate) fn record_interrupt_transcript(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    interrupt: &InterruptRequest,
) -> Result<()> {
    record_interrupted_turn(transcript, interrupt, false)
}

pub(super) fn record_interrupted_turn(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    interrupt: &InterruptRequest,
    failed: bool,
) -> Result<()> {
    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    let active_turn_id = recorder.active_turn_id()?;
    let identity_matches = recorder.current_context_branch_id().map(str::to_string)
        == interrupt.branch_id
        && active_turn_id == interrupt.turn_id;
    if !identity_matches {
        return Err(anyhow!(
            "interrupt transcript plan targets a different branch or turn: expected branch {:?}, turn {:?}; found branch {:?}, turn {:?}",
            interrupt.branch_id,
            interrupt.turn_id,
            recorder.current_context_branch_id(),
            active_turn_id,
        ));
    }
    let parent_tool_calls = if recorder.sequence() == interrupt.transcript_revision {
        interrupt.parent_tool_calls.clone()
    } else {
        recorder.unfinished_tool_calls_in_active_turn()?
    };

    let mut events = parent_tool_calls
        .iter()
        .map(|(call_id, name)| {
            (
                TranscriptEvent::ToolCallCancelled {
                    call_id: call_id.clone(),
                    name: name.clone(),
                },
                interrupt.branch_id.clone(),
            )
        })
        .collect::<Vec<_>>();
    if let Some(turn_id) = interrupt.turn_id {
        events.push((
            TranscriptEvent::TurnInterrupted {
                turn_id: Some(turn_id),
                waiting_ms: Some(recorder.user_wait.elapsed_ms()),
                failed,
            },
            interrupt.branch_id.clone(),
        ));
    }
    if events.is_empty() {
        return Ok(());
    }
    recorder.append_transaction(events)?;
    recorder.clear_reasoning_observations();
    Ok(())
}

pub(crate) fn close_failed_turn(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    subagent_runtime: &SubagentPool,
) -> Result<()> {
    derive_interrupt_request(transcript, subagent_runtime)
        .and_then(|interrupt| record_interrupted_turn(transcript, &interrupt, true))
        .and_then(|()| rehydrate_agent_from_transcript(agent, transcript))
}

pub(super) fn recovery_events(
    recorder: &TranscriptRecorder,
) -> Vec<(TranscriptEvent, Option<String>)> {
    let mut turns = recorder.turns.active().collect::<Vec<_>>();
    turns.sort_unstable_by_key(|(id, branch, _)| (*id, *branch));

    let mut events = Vec::new();
    let mut interrupted = Vec::new();
    for (turn_id, branch, calls) in turns {
        let branch = (branch != ROOT_CONTEXT_BRANCH_ID).then(|| branch.to_owned());
        for (call_id, name) in calls {
            events.push((
                TranscriptEvent::ToolCallCancelled {
                    call_id: call_id.clone(),
                    name: name.clone(),
                },
                branch.clone(),
            ));
        }
        interrupted.push((
            TranscriptEvent::TurnInterrupted {
                turn_id: Some(turn_id),
                waiting_ms: None,
                failed: false,
            },
            branch,
        ));
    }
    events.extend(interrupted_tasks(recorder.records()));
    events.extend(interrupted);
    events
}

fn interrupted_tasks(records: &[TranscriptRecord]) -> Vec<(TranscriptEvent, Option<String>)> {
    let mut finished_shells = HashSet::new();
    let mut finished_background_shells = HashSet::new();
    let mut seen_runs = HashSet::new();
    let mut events = Vec::new();
    for record in records.iter().rev() {
        let event = match &record.event {
            TranscriptEvent::BackgroundShellFinished { task_id, .. } => {
                finished_background_shells.insert((record.context_branch_id.as_deref(), task_id));
                continue;
            }
            TranscriptEvent::BackgroundShellStarted { task_id, .. } => {
                if finished_background_shells
                    .remove(&(record.context_branch_id.as_deref(), task_id))
                {
                    continue;
                }
                TranscriptEvent::BackgroundShellFinished {
                    task_id: task_id.clone(),
                    result: BackgroundShellResult::Interrupted,
                }
            }
            TranscriptEvent::UserShellFinished { id, .. } => {
                finished_shells.insert(id);
                continue;
            }
            TranscriptEvent::UserShellStarted { id, command } if !finished_shells.remove(id) => {
                TranscriptEvent::UserShellFinished {
                    id: id.clone(),
                    command: command.clone(),
                    result: Err("Interrupted while resuming the session".into()),
                }
            }
            TranscriptEvent::SubagentResult { run_id, .. } => {
                seen_runs.insert(run_id);
                continue;
            }
            TranscriptEvent::SubagentStarted {
                run_id,
                parent_session_id,
                parent_run_id,
                child_session_id,
                agent_name,
                ..
            } if parent_session_id == &record.session_id && seen_runs.insert(run_id) => {
                TranscriptEvent::SubagentResult {
                    run_id: run_id.clone(),
                    parent_session_id: parent_session_id.clone(),
                    parent_run_id: parent_run_id.clone(),
                    child_session_id: child_session_id.clone(),
                    agent_name: agent_name.clone(),
                    status: "interrupted".into(),
                    summary: "Interrupted while resuming the parent session".into(),
                    background: false,
                    structured_result: None,
                }
            }
            _ => continue,
        };
        events.push((event, record.context_branch_id.clone()));
    }
    events.reverse();
    events
}

#[cfg(test)]
#[path = "../../tests/internal/session/interrupt/interrupt_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/internal/session/interrupt/interrupt_integration_tests.rs"]
mod integration_tests;
