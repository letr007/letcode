use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent};
use crate::projection::fork_point;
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
