use super::{
    TranscriptRecord, any_record_where, read_records_allow_partial_tail, record_is_session_content,
    session_index,
};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn workspace_root(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn child_session_path(base_dir: impl AsRef<Path>, child_session_id: &str) -> PathBuf {
    session_path(&child_sessions_dir(base_dir), child_session_id)
}

#[cfg(test)]
pub(crate) fn read_child_session_records(
    base_dir: impl AsRef<Path>,
    child_session_id: &str,
) -> Result<Vec<TranscriptRecord>> {
    super::read_records(child_session_path(base_dir, child_session_id))
}

pub(crate) fn read_child_session_records_allow_partial_tail(
    base_dir: impl AsRef<Path>,
    child_session_id: &str,
) -> Result<Vec<TranscriptRecord>> {
    read_records_allow_partial_tail(child_session_path(base_dir, child_session_id))
}

pub fn remove_empty_session_file(path: impl AsRef<Path>) -> Result<bool> {
    let path = path.as_ref();
    if any_record_where(path, record_is_session_content)? {
        return Ok(false);
    }

    let session_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string);
    fs::remove_file(path).with_context(|| {
        format!(
            "failed to remove empty session transcript '{}'",
            path.display()
        )
    })?;
    if let (Some(base_dir), Some(session_id)) = (path.parent(), session_id) {
        session_index::remove_session(base_dir, &session_id);
    }
    Ok(true)
}

pub(crate) fn remove_session_index_row(base_dir: &Path, session_id: &str) {
    session_index::remove_session(base_dir, session_id);
}

pub fn child_sessions_dir(base_dir: impl AsRef<Path>) -> PathBuf {
    base_dir.as_ref().join("children")
}

pub(super) fn session_path(base_dir: &Path, session_id: &str) -> PathBuf {
    base_dir.join(format!("{session_id}.jsonl"))
}

pub(super) fn generate_session_id() -> String {
    static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(0);
    let suffix = NEXT_SESSION_ID.fetch_add(1, Ordering::SeqCst);
    format!("{}-{}-{suffix}", unix_timestamp_ms(), process::id())
}

pub(crate) fn unix_timestamp_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
