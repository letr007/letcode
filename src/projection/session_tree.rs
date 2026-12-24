use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::user_content::UserMessageContent;

/// A stable, append-only transcript entry suitable for session-history UIs.
///
/// IDs deliberately derive from the journal sequence rather than mutable tree
/// position. Parent links follow the persisted branch path so legacy transcripts
/// remain readable without being rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionHistoryEntry {
    pub id: String,
    pub parent_id: Option<String>,
    pub sequence: u64,
    pub branch_id: String,
    pub kind: SessionHistoryEntryKind,
    pub label: String,
    pub user_content: Option<UserMessageContent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionHistoryEntryKind {
    User,
    Assistant,
    Other,
}

#[derive(Debug)]
struct BranchDefinition {
    parent_branch_id: String,
    base_sequence: u64,
}

pub(crate) fn project_session_history_tree(
    records: &[TranscriptRecord],
) -> Vec<SessionHistoryEntry> {
    use std::collections::BTreeMap;

    let mut entries = Vec::new();
    let mut branches = BTreeMap::<String, BranchDefinition>::new();
    let mut branch_leaves = BTreeMap::<String, String>::new();

    for record in records {
        if let TranscriptEvent::ContextBranchCreated {
            branch_id,
            parent_branch_id,
            base_sequence,
            ..
        } = &record.event
        {
            branches.insert(
                branch_id.clone(),
                BranchDefinition {
                    parent_branch_id: parent_branch_id.clone(),
                    base_sequence: *base_sequence,
                },
            );
            continue;
        }

        if !record.event.is_session_history_entry()
            || matches!(&record.event, TranscriptEvent::ReasoningMessage { content, .. } if content.is_empty())
        {
            continue;
        }

        let branch_id = record
            .context_branch_id
            .clone()
            .unwrap_or_else(|| crate::event_store::ROOT_CONTEXT_BRANCH_ID.into());
        let parent_id = branch_leaves
            .get(&branch_id)
            .cloned()
            .or_else(|| branch_anchor_entry_id(&branch_id, &branches, &entries));
        let id = format!("entry-{}", record.sequence);
        let (kind, label, user_content) = entry_details(&record.event);
        entries.push(SessionHistoryEntry {
            id: id.clone(),
            parent_id,
            sequence: record.sequence,
            branch_id: branch_id.clone(),
            kind,
            label,
            user_content,
        });
        branch_leaves.insert(branch_id, id.clone());
    }

    entries
}

fn branch_anchor_entry_id(
    branch_id: &str,
    branches: &std::collections::BTreeMap<String, BranchDefinition>,
    entries: &[SessionHistoryEntry],
) -> Option<String> {
    let definition = branches.get(branch_id)?;
    entry_at_or_before(
        &definition.parent_branch_id,
        definition.base_sequence,
        branches,
        entries,
    )
}

fn entry_at_or_before(
    branch_id: &str,
    sequence: u64,
    branches: &std::collections::BTreeMap<String, BranchDefinition>,
    entries: &[SessionHistoryEntry],
) -> Option<String> {
    if let Some(entry) = entries
        .iter()
        .rev()
        .find(|entry| entry.branch_id == branch_id && entry.sequence <= sequence)
    {
        return Some(entry.id.clone());
    }

    let definition = branches.get(branch_id)?;
    entry_at_or_before(
        &definition.parent_branch_id,
        sequence.min(definition.base_sequence),
        branches,
        entries,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryNavigationState {
    pub target_sequence: u64,
    pub redo_stack: Vec<u64>,
}

pub(crate) fn history_navigation_state(
    records: &[TranscriptRecord],
) -> Option<HistoryNavigationState> {
    last_navigation(records).map(|(_, state)| state)
}

fn last_navigation(records: &[TranscriptRecord]) -> Option<(u64, HistoryNavigationState)> {
    for record in records.iter().rev() {
        match &record.event {
            TranscriptEvent::HistoryNavigation {
                target_sequence,
                redo_stack,
                redo_target_sequence,
                ..
            } => {
                let mut redo_stack = redo_stack.clone();
                // Journals written before redo became a stack remain readable.
                if redo_stack.is_empty() {
                    redo_stack.extend(redo_target_sequence);
                }
                return Some((
                    record.sequence,
                    HistoryNavigationState {
                        target_sequence: *target_sequence,
                        redo_stack,
                    },
                ));
            }
            TranscriptEvent::UserMessage { .. }
            | TranscriptEvent::TurnStarted(_)
            | TranscriptEvent::UserShellStarted { .. } => return None,
            _ => {}
        }
    }
    None
}

pub(crate) fn fork_point(records: &[TranscriptRecord], branch_id: &str) -> Option<u64> {
    let (navigation, state) = last_navigation(records)?;
    let (active, checkout) =
        latest_checkout(records).unwrap_or((crate::event_store::ROOT_CONTEXT_BRANCH_ID, 0));
    if active != branch_id || checkout > navigation {
        return None;
    }
    let target = state.target_sequence;
    let mut base = target;
    let after_target = records.partition_point(|record| record.sequence <= target);
    for record in &records[after_target..] {
        if record
            .context_branch_id
            .as_deref()
            .unwrap_or(crate::event_store::ROOT_CONTEXT_BRANCH_ID)
            != branch_id
        {
            continue;
        }
        match &record.event {
            TranscriptEvent::TurnFinalized(_) | TranscriptEvent::TurnInterrupted { .. }
                if target != 0 =>
            {
                base = record.sequence;
            }
            TranscriptEvent::UserShellStarted { .. } => return Some(base),
            event if event.is_session_history_entry() => return Some(base),
            _ => {}
        }
    }
    None
}

pub(crate) fn latest_checkout(records: &[TranscriptRecord]) -> Option<(&str, u64)> {
    for record in records.iter().rev() {
        if let TranscriptEvent::ContextCheckout { branch_id, .. } = &record.event {
            return Some((branch_id, record.sequence));
        }
    }
    None
}

fn entry_details(
    event: &TranscriptEvent,
) -> (SessionHistoryEntryKind, String, Option<UserMessageContent>) {
    match event {
        TranscriptEvent::UserMessage { content } => (
            SessionHistoryEntryKind::User,
            content.display_text(),
            Some(content.clone()),
        ),
        TranscriptEvent::AssistantTurn(turn) => (
            SessionHistoryEntryKind::Assistant,
            turn.display_text().unwrap_or_else(|| {
                if turn.calls().next().is_none() {
                    "Assistant turn".into()
                } else {
                    "Tool calls".into()
                }
            }),
            None,
        ),
        TranscriptEvent::AssistantMessage { content } => {
            (SessionHistoryEntryKind::Assistant, content.clone(), None)
        }
        TranscriptEvent::ReasoningMessage { content, .. } => {
            (SessionHistoryEntryKind::Assistant, content.clone(), None)
        }
        TranscriptEvent::AssistantToolCallBatch { text, .. } => (
            SessionHistoryEntryKind::Assistant,
            text.clone().unwrap_or_else(|| "Tool calls".into()),
            None,
        ),
        TranscriptEvent::ToolCallStarted { name, .. } => {
            (SessionHistoryEntryKind::Assistant, name.to_string(), None)
        }
        TranscriptEvent::ToolCallFinished { name, ok, .. } => (
            SessionHistoryEntryKind::Other,
            format!("{name} {}", if *ok { "completed" } else { "failed" }),
            None,
        ),
        TranscriptEvent::ToolCallCancelled { name, .. } => (
            SessionHistoryEntryKind::Other,
            format!("{name} cancelled"),
            None,
        ),
        TranscriptEvent::UserShellFinished { command, .. } => (
            SessionHistoryEntryKind::Other,
            format!("User shell: {command}"),
            None,
        ),
        TranscriptEvent::InternalContinuation { text, .. } => {
            (SessionHistoryEntryKind::Other, text.clone(), None)
        }
        TranscriptEvent::ContextCompaction(_) => (
            SessionHistoryEntryKind::Other,
            "Context compacted".into(),
            None,
        ),
        TranscriptEvent::HistoryApplied(_) => (
            SessionHistoryEntryKind::Other,
            "History applied".into(),
            None,
        ),
        TranscriptEvent::LogicalCheckpoint(_) => (
            SessionHistoryEntryKind::Other,
            "Logical checkpoint".into(),
            None,
        ),
        TranscriptEvent::ContextExperimentReturned { summary, .. } => {
            (SessionHistoryEntryKind::Other, summary.clone(), None)
        }
        TranscriptEvent::Error { message } => {
            (SessionHistoryEntryKind::Other, message.clone(), None)
        }
        _ => unreachable!("only session history events reach the tree projection"),
    }
}

#[cfg(test)]
#[path = "../../tests/internal/projection/session_tree/session_tree_tests.rs"]
mod tests;
