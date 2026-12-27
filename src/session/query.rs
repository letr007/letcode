use super::SessionManager;
use super::handle::Endpoint;
use super::lifecycle::session_file_id;
use crate::event_store::archive::delete_session_family;
use crate::event_store::{TranscriptRecord, read_session_history};
use anyhow::{Result, anyhow, ensure};

mod member;
mod shell;
pub(crate) use member::SessionMembers;
pub(super) use shell::ShellSnapshot;
pub(crate) use shell::{SessionUserShell, SessionUserShellState, project_user_shells};

impl SessionManager {
    pub(crate) fn history(&self, id: &str) -> Result<Vec<TranscriptRecord>> {
        self.history_with(id, |_| ()).map(|(records, _)| records)
    }

    pub(super) fn history_with<T>(
        &self,
        id: &str,
        live: impl FnOnce(&Endpoint) -> T,
    ) -> Result<(Vec<TranscriptRecord>, Option<T>)> {
        self.read_with(id, read_session_history, live)
    }

    fn read_with<T>(
        &self,
        id: &str,
        read: impl FnOnce(&std::path::Path, &str) -> Result<Vec<TranscriptRecord>>,
        live: impl FnOnce(&Endpoint) -> T,
    ) -> Result<(Vec<TranscriptRecord>, Option<T>)> {
        ensure!(session_file_id(id), "invalid session ID");
        let Some(handle) = self.get(id) else {
            return Ok((read(self.sessions_dir(), id)?, None));
        };
        if let Some(transcript) = handle.0.transcript.upgrade() {
            let recorder = transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            if recorder.session_id() == id {
                return Ok((
                    recorder.records().to_vec(),
                    self.with_active(&handle, live).ok(),
                ));
            }
        }
        let records = read(self.sessions_dir(), id)?;
        Ok((records, self.with_active(&handle, live).ok()))
    }

    pub(crate) fn delete_history(&self, id: &str) -> Result<usize> {
        ensure!(session_file_id(id), "invalid session ID");
        let deleted = delete_session_family(self.sessions_dir(), id)?;
        self.directory.inactive(id, true);
        Ok(deleted)
    }
}
