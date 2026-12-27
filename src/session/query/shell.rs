use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::session::output::OutputWindow;
use crate::session::{SessionInstanceId, SessionManager, SessionTransportEvent, SessionView};
use crate::tool::command::ShellResult;
use indexmap::IndexMap;
use std::collections::BTreeMap;

pub(crate) struct SessionUserShell {
    pub session_id: String,
    pub sequence: u64,
    pub command: String,
    pub state: SessionUserShellState,
}

pub(crate) enum SessionUserShellState {
    Running(OutputWindow),
    Finished(Result<ShellResult, String>),
    Interrupted,
}

pub(in crate::session) struct ShellSnapshot {
    running: Vec<(String, SessionUserShell)>,
    carried: BTreeMap<String, u64>,
}

impl From<&SessionView> for ShellSnapshot {
    fn from(view: &SessionView) -> Self {
        let mut running = Vec::with_capacity(view.user_shells.len());
        let mut carried = view.carried_shells.clone();
        for (id, event) in &view.user_shells {
            if let SessionTransportEvent::UserShellStarted {
                session_id,
                command,
                sequence,
                ..
            } = event
            {
                carried.remove(id);
                running.push((
                    id.clone(),
                    SessionUserShell {
                        session_id: session_id.clone(),
                        command: command.clone(),
                        sequence: *sequence,
                        state: SessionUserShellState::Running(
                            view.output.shells.get(id).cloned().unwrap_or_default(),
                        ),
                    },
                ));
            }
        }
        Self { running, carried }
    }
}

impl SessionManager {
    pub(crate) fn shells(
        &self,
        id: &str,
    ) -> anyhow::Result<(
        Option<SessionInstanceId>,
        IndexMap<String, SessionUserShell>,
    )> {
        let (records, live) = self.history_with(id, |endpoint| {
            (endpoint.instance_id, endpoint.publication.shell_snapshot())
        })?;
        let selected = crate::projection::selected_source_records(
            &records,
            crate::session::restore::default_resume_cursor(),
        )?;
        let mut shells = project_user_shells(&selected);
        let instance_id = live.map(|(instance, snapshot)| {
            let ShellSnapshot {
                running: mut overlays,
                mut carried,
            } = snapshot;
            for record in records.iter().rev() {
                if carried.is_empty() {
                    break;
                }
                if let TranscriptEvent::UserShellFinished {
                    id,
                    command,
                    result,
                } = &record.event
                    && let Some(&sequence) = carried.get(id)
                    && record.sequence > sequence
                {
                    carried.remove(id);
                    overlays.push((
                        id.clone(),
                        SessionUserShell {
                            session_id: record.session_id.clone(),
                            sequence,
                            command: command.clone(),
                            state: SessionUserShellState::Finished(result.clone()),
                        },
                    ));
                }
            }
            overlays.sort_by_key(|(_, shell)| shell.sequence);
            shells.extend(overlays);
            instance
        });
        Ok((instance_id, shells))
    }
}

pub(crate) fn project_user_shells(
    records: &[TranscriptRecord],
) -> IndexMap<String, SessionUserShell> {
    let mut shells = IndexMap::<String, SessionUserShell>::new();
    for record in records {
        let (id, command, sequence, state) = match &record.event {
            TranscriptEvent::UserShellStarted { id, command } => (
                id,
                command,
                record.sequence,
                SessionUserShellState::Interrupted,
            ),
            TranscriptEvent::UserShellFinished {
                id,
                command,
                result,
            } => {
                let sequence = shells
                    .get(id)
                    .map_or(record.sequence, |shell| shell.sequence);
                (
                    id,
                    command,
                    sequence,
                    SessionUserShellState::Finished(result.clone()),
                )
            }
            _ => continue,
        };
        shells.insert(
            id.clone(),
            SessionUserShell {
                session_id: record.session_id.clone(),
                command: command.clone(),
                sequence,
                state,
            },
        );
    }
    shells
}

#[cfg(test)]
#[path = "../../../tests/internal/session/query/shell/shell_tests.rs"]
mod tests;
