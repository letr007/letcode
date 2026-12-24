use anyhow::Result;

use crate::runtime_context::RuntimeActiveContext;


pub(super) fn runtime_context_from_records(
    records: &[crate::event_store::TranscriptRecord],
    session_id: &str,
    branch_id: Option<&str>,
) -> Result<RuntimeActiveContext> {
    let snapshot = crate::projection::project_runtime_restore_snapshot(
        session_id.to_string(),
        records.to_vec(),
        crate::projection::SessionContextCursor {
            branch_id: branch_id.map(str::to_string),
            leaf_sequence: None,
        },
        &[],
    )?
    .snapshot;
    RuntimeActiveContext::try_from(&snapshot)
}

pub(super) fn project_runtime_restore_snapshot_with_children(
    session_id: &str,
    records: Vec<crate::event_store::TranscriptRecord>,
    cursor: crate::projection::SessionContextCursor,
    sessions_dir: &std::path::Path,
) -> Result<crate::projection::RuntimeRestoreSnapshot> {
    crate::session::project_runtime_restore_snapshot_with_children(
        session_id,
        records,
        cursor,
        sessions_dir,
    )
}
