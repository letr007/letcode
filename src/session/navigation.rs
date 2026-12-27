use crate::event_store::{HistoryNavigationOperation, ROOT_CONTEXT_BRANCH_ID, TranscriptEvent};
use crate::projection::user_content::UserMessageContent;
use crate::projection::{fork_point, history_navigation_state, project_session_history_tree};
use crate::session::TranscriptRecorder;
use anyhow::{Result, anyhow};

pub(super) struct Fork {
    parent: String,
    branch: String,
    base: u64,
}

impl Fork {
    pub(super) fn at_cursor(recorder: &TranscriptRecorder) -> Result<Option<Self>> {
        let parent = recorder
            .current_context_branch_id()
            .unwrap_or(ROOT_CONTEXT_BRANCH_ID);
        let Some(base) = fork_point(recorder.records(), parent) else {
            return Ok(None);
        };
        let sequence = recorder
            .sequence()
            .checked_add(1)
            .ok_or_else(|| anyhow!("transcript sequence overflow"))?;
        Ok(Some(Self {
            parent: parent.to_owned(),
            branch: format!("history-{sequence}"),
            base,
        }))
    }

    pub(super) fn commit(
        self,
        recorder: &mut TranscriptRecorder,
        input: impl IntoIterator<Item = TranscriptEvent>,
    ) -> Result<u64> {
        let mut events = vec![
            (
                TranscriptEvent::ContextBranchCreated {
                    branch_id: self.branch.clone(),
                    parent_branch_id: self.parent,
                    base_sequence: self.base,
                    label: None,
                },
                None,
            ),
            (
                TranscriptEvent::ContextCheckout {
                    branch_id: self.branch.clone(),
                    leaf_sequence: self.base,
                },
                None,
            ),
        ];
        let first_input = events.len();
        events.extend(
            input
                .into_iter()
                .map(|event| (event, Some(self.branch.clone()))),
        );
        let sequence = recorder.append_transaction(events)?[first_input].sequence;
        recorder.set_current_context_branch_id(Some(self.branch));
        Ok(sequence)
    }
}

pub(super) enum Navigation {
    Undo,
    Redo,
    Jump(String),
    Select(String),
}

pub(super) enum NavigationFailure {
    NothingToUndo,
    AtStart,
    TargetUnavailable,
    NothingToRedo,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for NavigationFailure {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

pub(super) struct Destination {
    pub branch_id: String,
    pub position: u64,
    pub target: u64,
    pub operation: HistoryNavigationOperation,
    pub redo_stack: Vec<u64>,
    pub draft: Option<UserMessageContent>,
}

impl Navigation {
    pub(super) fn resolve(
        self,
        recorder: &TranscriptRecorder,
    ) -> Result<Destination, NavigationFailure> {
        let entries = project_session_history_tree(recorder.records());
        let mut redo_stack = Vec::new();
        let mut draft = None;
        let (target, operation) = match self {
            Self::Undo => {
                let state = history_navigation_state(recorder.records());
                if let Some(state) = state {
                    if state.target_sequence == 0 {
                        return Err(NavigationFailure::AtStart);
                    }
                    redo_stack = state.redo_stack;
                }
                let current = entries
                    .iter()
                    .find(|entry| entry.is_current)
                    .ok_or(NavigationFailure::NothingToUndo)?;
                redo_stack.push(current.sequence);
                (current.undo_target, HistoryNavigationOperation::Undo)
            }
            Self::Redo => {
                redo_stack = history_navigation_state(recorder.records())
                    .ok_or(NavigationFailure::NothingToRedo)?
                    .redo_stack;
                let target = redo_stack.pop().ok_or(NavigationFailure::NothingToRedo)?;
                (target, HistoryNavigationOperation::Redo)
            }
            Self::Jump(id) => (entry_sequence(&id)?, HistoryNavigationOperation::Navigate),
            Self::Select(id) => {
                let selected = entry_sequence(&id)?;
                let target = if selected == 0 {
                    0
                } else {
                    let entry = entries
                        .iter()
                        .find(|entry| entry.sequence == selected)
                        .ok_or_else(|| anyhow!("history target {selected} is unavailable"))?;
                    let id = entry
                        .tree_target_id()
                        .ok_or(NavigationFailure::TargetUnavailable)?;
                    draft = entry.user_content.clone();
                    entry_sequence(&id)?
                };
                (target, HistoryNavigationOperation::Navigate)
            }
        };
        let (target, branch_id, position) = if target == 0 {
            (0, ROOT_CONTEXT_BRANCH_ID.to_owned(), 0)
        } else {
            let entry = entries
                .iter()
                .find(|entry| entry.sequence == target)
                .or_else(|| match operation {
                    HistoryNavigationOperation::Redo => {
                        entries.iter().find(|entry| entry.position == Some(target))
                    }
                    _ => None,
                })
                .ok_or_else(|| anyhow!("history target {target} is unavailable"))?;
            (
                entry.sequence,
                entry.branch_id.clone(),
                entry.position.ok_or(NavigationFailure::TargetUnavailable)?,
            )
        };
        Ok(Destination {
            branch_id,
            position,
            target,
            operation,
            redo_stack,
            draft,
        })
    }
}

fn entry_sequence(id: &str) -> Result<u64> {
    id.strip_prefix("entry-")
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| anyhow!("invalid history entry id '{id}'"))
}
