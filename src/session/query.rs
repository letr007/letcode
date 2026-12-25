use super::SessionManager;
use super::archive::delete_session_family;
use super::lifecycle::session_file_id;
use crate::event_store::{TranscriptRecord, read_session_history};
use anyhow::{Result, anyhow, ensure};

impl SessionManager {
    pub(crate) fn history(&self, id: &str) -> Result<Vec<TranscriptRecord>> {
        ensure!(session_file_id(id), "invalid session ID");
        if let Some(handle) = self.get(id)
            && let Some(live) = handle.0.transcript.upgrade()
        {
            let recorder = live
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            if recorder.session_id() == id {
                return Ok(recorder.records().to_vec());
            }
        }
        read_session_history(self.sessions_dir(), id)
    }

    pub(crate) fn delete_history(&self, id: &str) -> Result<usize> {
        ensure!(session_file_id(id), "invalid session ID");
        let deleted = delete_session_family(self.sessions_dir(), id)?;
        self.directory.inactive(id, true);
        Ok(deleted)
    }
}
