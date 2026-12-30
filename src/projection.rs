mod branch;
mod checkpoint;
pub(crate) mod context_history;
pub(crate) mod context_tree;
pub(crate) mod context_view;
mod history;
mod history_details;
mod job_board;
pub(crate) mod protocol_frames;
mod restore;
mod runtime;
pub(crate) mod runtime_context;
mod session_tree;
mod snapshot;
pub(crate) mod timing;
mod turn;
pub(crate) mod user_content;
mod validation;
mod workflow;
pub(crate) mod workflow_state;

pub(crate) use branch::effective_branch_id_at_frontier;
pub(crate) use context_tree::replay_context_tree;
pub(crate) use history::{project_side_history, raw_protocol_source_entries};
pub(crate) use history::{
    restore_latest_fake_client_projection, restore_latest_fast_mode,
    restore_latest_model_projection, restore_latest_reasoning_effort_projection,
    restore_max_turn_id_projection,
};
pub(crate) use history_details::{SessionHistoryDetail, SessionHistoryToolStatus};
pub(crate) use job_board::{project_child_session_summaries, project_subagent_jobs};
pub(crate) use restore::restore_subagents_policy;
pub use restore::{
    format_context_experiment_return, restore_latest_fake_client, restore_latest_model,
    restore_latest_reasoning_effort,
};
pub(crate) use session_tree::{
    SessionHistoryEntry, SessionHistoryEntryKind, fork_point, history_navigation_state,
    latest_checkout, project_session_history_tree,
};
pub(crate) use snapshot::{
    RuntimeRestoreSnapshot, SessionContextCursor, project_recorded_runtime_restore_snapshot,
    project_runtime_active_context, project_runtime_restore_snapshot, resolve_branch_records,
    selected_source_records,
};
pub use turn::TurnOutcome;
pub(crate) use turn::{BranchTurn, TurnEnd, TurnProjection};
pub(crate) use validation::{
    context_compaction_validation_scope, validate_context_compaction_event_in_scope,
    validate_history_event_in_scope,
};
pub use workflow::restore_latest_todo_snapshot;

use branch::{
    branch_parent_id, branch_tip_for_records, build_branch_index, collect_branch_path_records,
    resolve_active_branch_id, resolve_branch_context,
};
use history::{
    active_turn_segment_from_lifecycle_records, checkpoint_spans_from_history,
    restore_history_projection,
};
use runtime::runtime_projection_records;
use snapshot::{ResolvedBranchContext, context_scope_revision};

#[cfg(test)]
pub(crate) use branch::list_context_branches;
#[cfg(test)]
pub(crate) use checkpoint::{
    prepare_logical_checkpoint_candidate, validate_logical_checkpoint_candidate,
};
#[cfg(test)]
pub(crate) use context_tree::project_context_tree;
#[cfg(test)]
pub(crate) use history::restore_session_history_projection;
#[cfg(test)]
pub(crate) use restore::{
    restore_compacted_conversation_messages, restore_conversation_messages,
    restore_latest_permission_mode, restore_max_turn_id, restore_runtime_snapshot,
    restore_session_history, restore_session_protocol_frames,
};
#[cfg(test)]
pub(crate) use session_tree::HistoryNavigationState;
#[cfg(test)]
pub(crate) use snapshot::{
    ContextBranchInfo, build_session_context_snapshot, project_context_tree_for_active_branch,
    project_context_view, project_session_restore_snapshot,
    restore_session_protocol_frames_projection,
};
#[cfg(test)]
pub(crate) use validation::{sanitize_compaction_summary_body, validate_context_projection_events};

#[cfg(test)]
#[path = "../tests/internal/projection/projection_tests.rs"]
mod tests;
