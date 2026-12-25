use std::collections::HashSet;

use crate::event_store::{
    BackgroundShellResult, ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord,
};
use crate::session::TranscriptRecorder;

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
#[path = "../../tests/internal/session/interrupt/tests.rs"]
mod tests;
