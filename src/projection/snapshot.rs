use super::branch::resolve_branch_context;
#[cfg(test)]
use super::restore::history_item_to_conversation_message;
use super::runtime::{
    self, runtime_projection_records, runtime_snapshot_from_resolved_context_unbound,
};
use super::validation::validate_projection_events;
use super::{
    project_workflow_state, restore_latest_model_projection,
    restore_latest_permission_mode_projection, restore_max_turn_id_projection,
};
#[cfg(test)]
use super::{
    replay_context_tree, restore_session_history_projection, validate_context_projection_events,
};
#[cfg(test)]
use crate::context_view::{self, ContextViewProjection};
#[cfg(test)]
use crate::event_store::ConversationMessage;
use crate::event_store::{ChildSessionSummary, TranscriptRecord};
use crate::protocol_frames::ProtocolFrame;
#[cfg(test)]
use crate::protocol_frames::history_items_to_frames;
#[cfg(test)]
use crate::request_builder::HistoryItem;
use crate::runtime_context::RuntimeSnapshot;

#[derive(Debug, Clone)]
pub(crate) struct SessionContextCursor {
    pub branch_id: Option<String>,
    pub leaf_sequence: Option<u64>,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct SessionRestoreSnapshot {
    pub session_id: String,
    pub branch_id: String,
    pub leaf_sequence: u64,
    pub records: Vec<TranscriptRecord>,
    pub messages: Vec<ConversationMessage>,
    pub history: Vec<HistoryItem>,
    pub latest_model: Option<String>,
    pub max_turn_id: u64,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct RuntimeRestoreSnapshot {
    pub session_id: String,
    pub branch_id: String,
    pub leaf_sequence: u64,
    pub records: Vec<TranscriptRecord>,
    pub protocol_frames: Vec<ProtocolFrame>,
    pub snapshot: RuntimeSnapshot,
    pub latest_model: Option<String>,
    pub latest_permission_mode: Option<String>,
    pub max_turn_id: u64,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextBranchInfo {
    pub branch_id: String,
    pub parent_branch_id: Option<String>,
    pub label: Option<String>,
    pub tip_sequence: u64,
    pub is_current: bool,
}

#[cfg(test)]
pub(crate) fn project_session_restore_snapshot(
    session_id: String,
    records: Vec<TranscriptRecord>,
) -> anyhow::Result<SessionRestoreSnapshot> {
    build_session_context_snapshot(
        session_id,
        records,
        SessionContextCursor {
            branch_id: None,
            leaf_sequence: None,
        },
    )
}

#[cfg(test)]
pub(crate) fn project_context_view(
    records: &[TranscriptRecord],
) -> anyhow::Result<ContextViewProjection> {
    context_view::project_context_view(records)
}

#[cfg(test)]
pub(crate) fn project_context_tree_for_active_branch(
    records: &[TranscriptRecord],
    current_branch_id: Option<&str>,
) -> anyhow::Result<crate::context_tree::ContextTreeState> {
    let resolved = resolve_branch_context(
        records,
        SessionContextCursor {
            branch_id: current_branch_id.map(str::to_owned),
            leaf_sequence: None,
        },
    )?;
    replay_context_tree(&runtime_projection_records(records, &resolved))
}

pub(crate) fn resolve_branch_records(
    records: &[TranscriptRecord],
    cursor: SessionContextCursor,
) -> anyhow::Result<Vec<TranscriptRecord>> {
    Ok(resolve_branch_context(records, cursor)?.records)
}

#[derive(Debug)]
pub(super) struct ResolvedBranchContext {
    pub(super) branch_id: String,
    pub(super) leaf_sequence: u64,
    pub(super) scope_checkout_sequence: Option<u64>,
    pub(super) records: Vec<TranscriptRecord>,
}

#[cfg(test)]
pub(crate) fn build_session_context_snapshot(
    session_id: String,
    records: Vec<TranscriptRecord>,
    cursor: SessionContextCursor,
) -> anyhow::Result<SessionRestoreSnapshot> {
    let resolved = resolve_branch_context(&records, cursor)?;
    validate_projection_events(
        &session_id,
        &records,
        &runtime_projection_records(&records, &resolved),
    )?;
    let history = restore_session_history_projection(&resolved.records);
    let messages = history
        .clone()
        .into_iter()
        .filter_map(history_item_to_conversation_message)
        .collect();
    let latest_model = restore_latest_model_projection(&resolved.records);
    // Turn IDs are allocated across the append-only session, independently of
    // the branch/leaf used for lifecycle and active-turn restoration.
    let max_turn_id = restore_max_turn_id_projection(&records);

    Ok(SessionRestoreSnapshot {
        session_id,
        branch_id: resolved.branch_id,
        leaf_sequence: resolved.leaf_sequence,
        records: resolved.records,
        messages,
        history,
        latest_model,
        max_turn_id,
    })
}

/// Builds only the runtime context consumers of `RuntimeContextUpdated` need.
/// History and composer frames are not part of that payload.
pub(crate) fn project_runtime_active_context(
    session_id: &str,
    records: &[TranscriptRecord],
    cursor: SessionContextCursor,
) -> anyhow::Result<crate::runtime_context::RuntimeActiveContext> {
    let resolved = resolve_branch_context(records, cursor)?;
    let context = runtime::RuntimeContextProjection::build(records, &resolved)?;

    Ok(crate::runtime_context::RuntimeActiveContext {
        session_id: session_id.to_string(),
        leaf_sequence: resolved.leaf_sequence,
        context_scope_revision: context_scope_revision(records, &resolved),
        active_context: context.active_context,
        context_tree: context.context_tree,
        context_view: context.context_view,
    })
}

pub(crate) fn project_runtime_restore_snapshot(
    session_id: String,
    records: Vec<TranscriptRecord>,
    cursor: SessionContextCursor,
    child_sessions: &[ChildSessionSummary],
) -> anyhow::Result<RuntimeRestoreSnapshot> {
    let resolved = resolve_branch_context(&records, cursor)?;
    validate_projection_events(
        &session_id,
        &records,
        &runtime_projection_records(&records, &resolved),
    )?;
    restore_snapshot_from_resolved(session_id, records, resolved, child_sessions)
}

/// Projects records held by an open recorder. The recorder validated them when
/// it loaded the journal or before appending them.
pub(crate) fn project_recorded_runtime_restore_snapshot(
    session_id: String,
    records: Vec<TranscriptRecord>,
    cursor: SessionContextCursor,
    child_sessions: &[ChildSessionSummary],
) -> anyhow::Result<RuntimeRestoreSnapshot> {
    let resolved = resolve_branch_context(&records, cursor)?;
    restore_snapshot_from_resolved(session_id, records, resolved, child_sessions)
}

fn restore_snapshot_from_resolved(
    session_id: String,
    records: Vec<TranscriptRecord>,
    resolved: ResolvedBranchContext,
    child_sessions: &[ChildSessionSummary],
) -> anyhow::Result<RuntimeRestoreSnapshot> {
    let latest_model = restore_latest_model_projection(&resolved.records);
    let latest_permission_mode = restore_latest_permission_mode_projection(&resolved.records);
    // Keep allocation global to this session while all active state below stays
    // scoped to the resolved branch and leaf.
    let max_turn_id = restore_max_turn_id_projection(&records);
    let mut snapshot = runtime_snapshot_from_resolved_context_unbound(
        &session_id,
        &records,
        &resolved,
        latest_model.as_deref(),
        child_sessions,
    )?;
    snapshot.workflow = project_workflow_state(&resolved.records).state;
    // The runtime projection is the authority for restored protocol identity.
    // Do not rebuild these from compatibility history, which deliberately has
    // no runtime IDs or transcript provenance.
    let protocol_frames = snapshot.active_protocol_frames();

    Ok(RuntimeRestoreSnapshot {
        session_id,
        branch_id: resolved.branch_id,
        leaf_sequence: resolved.leaf_sequence,
        records: resolved.records,
        protocol_frames,
        snapshot,
        latest_model,
        latest_permission_mode,
        max_turn_id,
    })
}

#[cfg(test)]
pub(crate) fn restore_session_protocol_frames_projection(
    records: &[TranscriptRecord],
) -> anyhow::Result<Vec<ProtocolFrame>> {
    validate_context_projection_events(records)?;
    Ok(history_items_to_frames(
        &restore_session_history_projection(records),
    ))
}

pub(super) fn context_scope_revision(
    _records: &[TranscriptRecord],
    resolved: &ResolvedBranchContext,
) -> u64 {
    resolved.scope_checkout_sequence.unwrap_or(0)
}
pub(crate) fn selected_source_records(
    records: &[TranscriptRecord],
    cursor: SessionContextCursor,
) -> anyhow::Result<Vec<TranscriptRecord>> {
    let resolved = resolve_branch_context(records, cursor)?;
    validate_projection_events("", records, &resolved.records)?;
    Ok(resolved.records)
}
