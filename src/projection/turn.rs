use std::collections::HashMap;

use anyhow::{Result, anyhow};

use super::validation::validated_branch_tip_records;
use super::{SessionContextCursor, resolve_branch_records};
use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Failed,
    Interrupted,
    Aborted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TurnEnd {
    pub outcome: TurnOutcome,
    pub recovered: bool,
}

impl TurnEnd {
    pub(crate) fn from_event(event: &TranscriptEvent) -> Option<Self> {
        let outcome = match event {
            TranscriptEvent::TurnFinalized(event) => match event.outcome.as_str() {
                "completed" => TurnOutcome::Completed,
                "failed" => TurnOutcome::Failed,
                "interrupted" => TurnOutcome::Interrupted,
                "aborted" => TurnOutcome::Aborted,
                _ => return None,
            },
            TranscriptEvent::TurnInterrupted { failed: true, .. } => TurnOutcome::Failed,
            TranscriptEvent::TurnInterrupted { .. } => TurnOutcome::Interrupted,
            _ => return None,
        };
        // Recovery closes dangling turns without a measured wait interval.
        let recovered = matches!(
            event,
            TranscriptEvent::TurnInterrupted {
                waiting_ms: None,
                failed: false,
                ..
            }
        );
        Some(Self { outcome, recovered })
    }
}

pub(crate) struct TurnProjection {
    branches: HashMap<String, BranchTurn>,
}

#[derive(Default)]
pub(crate) struct BranchTurn {
    pub(crate) turn_id: Option<u64>,
    pub(crate) unfinished_tool_calls: Vec<(String, String)>,
}

impl BranchTurn {
    fn from_records(records: &[TranscriptRecord]) -> Self {
        let mut turn = Self::default();
        for record in records {
            turn.apply(&record.event);
        }
        turn
    }

    fn start_call(&mut self, call_id: &str, name: &str) {
        if !self
            .unfinished_tool_calls
            .iter()
            .any(|(id, _)| id == call_id)
        {
            self.unfinished_tool_calls
                .push((call_id.to_owned(), name.to_owned()));
        }
    }

    fn apply(&mut self, event: &TranscriptEvent) {
        match event {
            TranscriptEvent::TurnStarted(event) => {
                self.turn_id = Some(event.turn_id);
                self.unfinished_tool_calls.clear();
            }
            TranscriptEvent::TurnInterrupted { turn_id, .. }
                if self.turn_id.is_none() || turn_id.is_none() || *turn_id == self.turn_id =>
            {
                *self = Self::default();
            }
            TranscriptEvent::TurnFinalized(event) if self.turn_id == Some(event.turn_id) => {
                *self = Self::default();
            }
            TranscriptEvent::AssistantTurn(turn) => {
                for call in turn.calls() {
                    self.start_call(&call.call_id, &call.name);
                }
            }
            TranscriptEvent::AssistantToolCallBatch { calls, .. } => {
                for call in calls {
                    self.start_call(&call.call_id, &call.name);
                }
            }
            TranscriptEvent::ToolCallStarted { call_id, name, .. } => {
                self.start_call(call_id, name)
            }
            TranscriptEvent::ToolCallFinished { call_id, .. }
            | TranscriptEvent::ToolCallCancelled { call_id, .. } => {
                self.unfinished_tool_calls.retain(|(id, _)| id != call_id);
            }
            _ => {}
        }
    }
}

impl TurnProjection {
    pub(crate) fn new() -> Self {
        Self {
            branches: HashMap::from([(ROOT_CONTEXT_BRANCH_ID.to_owned(), BranchTurn::default())]),
        }
    }

    pub(crate) fn restore(session_id: &str, records: &[TranscriptRecord]) -> Result<Self> {
        let mut branches = vec![ROOT_CONTEXT_BRANCH_ID.to_owned()];
        for record in records {
            if let TranscriptEvent::ContextBranchCreated { branch_id, .. } = &record.event {
                branches.push(branch_id.clone());
            }
        }
        let paths = validated_branch_tip_records(session_id, records, &branches)?;
        Ok(Self {
            branches: branches
                .into_iter()
                .zip(paths)
                .map(|(branch, path)| (branch, BranchTurn::from_records(&path)))
                .collect(),
        })
    }

    pub(crate) fn prepare_forks<'a>(
        records: &[TranscriptRecord],
        events: impl IntoIterator<Item = &'a TranscriptEvent>,
    ) -> Result<Vec<(String, BranchTurn)>> {
        let mut forks = Vec::new();
        for event in events {
            if let TranscriptEvent::ContextBranchCreated {
                branch_id,
                parent_branch_id,
                base_sequence,
                ..
            } = event
            {
                let prefix = resolve_branch_records(
                    records,
                    SessionContextCursor {
                        branch_id: Some(parent_branch_id.clone()),
                        leaf_sequence: Some(*base_sequence),
                    },
                )?;
                forks.push((branch_id.clone(), BranchTurn::from_records(&prefix)));
            }
        }
        Ok(forks)
    }

    pub(crate) fn apply(&mut self, forks: Vec<(String, BranchTurn)>, records: &[TranscriptRecord]) {
        self.branches.extend(forks);
        for record in records {
            let branch = record
                .context_branch_id
                .as_deref()
                .unwrap_or(ROOT_CONTEXT_BRANCH_ID);
            self.branches
                .entry(branch.to_owned())
                .or_default()
                .apply(&record.event);
        }
    }

    pub(crate) fn branch(&self, id: Option<&str>) -> Result<&BranchTurn> {
        let branch = id.unwrap_or(ROOT_CONTEXT_BRANCH_ID);
        self.branches
            .get(branch)
            .ok_or_else(|| anyhow!("active-turn tracker is unavailable for branch '{branch}'"))
    }

    pub(crate) fn active(&self) -> impl Iterator<Item = (u64, &str, &[(String, String)])> {
        self.branches.iter().filter_map(|(branch, turn)| {
            Some((
                turn.turn_id?,
                branch.as_str(),
                turn.unfinished_tool_calls.as_slice(),
            ))
        })
    }
}
