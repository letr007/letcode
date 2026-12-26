use super::history_details::{SessionHistoryDetail, ToolBatch};
use crate::event_store::{
    InternalContinuationSource, ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord,
};
use crate::projection::context_history::HistoryArchive;
use crate::projection::user_content::UserMessageContent;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionHistoryEntry {
    pub id: String,
    pub parent_id: Option<String>,
    pub sequence: u64,
    pub branch_id: String,
    pub kind: SessionHistoryEntryKind,
    pub label: String,
    pub user_content: Option<UserMessageContent>,
    pub details: Vec<SessionHistoryDetail>,
    pub is_current: bool,
    pub position: Option<u64>,
    pub undo_target: u64,
}

impl SessionHistoryEntry {
    pub(crate) fn tree_target_id(&self) -> Option<String> {
        self.position?;
        Some(if self.kind == SessionHistoryEntryKind::User {
            self.parent_id.clone().unwrap_or_else(|| "entry-0".into())
        } else {
            self.id.clone()
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionHistoryEntryKind {
    User,
    Assistant,
    Other,
}

#[derive(Default)]
struct Branch {
    head: Option<usize>,
    inherited: Option<usize>,
    trigger: Option<usize>,
    turn_anchor: Option<u64>,
    legacy_input: Option<u64>,
    reply: Reply,
}

#[derive(Default)]
struct Reply {
    reasoning: Vec<SessionHistoryDetail>,
    reasoning_start: Option<u64>,
    batch: ToolBatch,
    deferred: Vec<SessionHistoryEntry>,
}

impl Branch {
    fn entry(
        &self,
        entries: &[SessionHistoryEntry],
        branch_id: &str,
        sequence: u64,
        kind: SessionHistoryEntryKind,
        label: String,
    ) -> SessionHistoryEntry {
        let parent = self.head.map(|i| &entries[i]);
        SessionHistoryEntry {
            id: format!("entry-{sequence}"),
            parent_id: parent.map(|entry| entry.id.clone()),
            sequence,
            branch_id: branch_id.to_owned(),
            kind,
            label,
            user_content: None,
            details: Vec::new(),
            is_current: false,
            position: Some(sequence),
            undo_target: parent.map_or(0, |entry| entry.sequence),
        }
    }

    fn push(&mut self, entries: &mut Vec<SessionHistoryEntry>, mut entry: SessionHistoryEntry) {
        if entry.position.is_some() {
            entry.parent_id = self.head.map(|i| entries[i].id.clone());
            entry.undo_target = self
                .turn_anchor
                .or(match entry.kind {
                    SessionHistoryEntryKind::Assistant => self.legacy_input,
                    _ => None,
                })
                .unwrap_or_else(|| self.head.map_or(0, |i| entries[i].sequence));
            self.head = Some(entries.len());
        }
        entries.push(entry);
    }

    fn finish_reply(
        &mut self,
        entries: &mut Vec<SessionHistoryEntry>,
        branch_id: &str,
        end: Option<u64>,
    ) {
        let Reply {
            reasoning,
            reasoning_start,
            mut batch,
            deferred,
        } = std::mem::take(&mut self.reply);
        if batch.has_calls() || batch.declared {
            let label = batch.label.take().unwrap_or_else(|| "Tool calls".into());
            let mut entry = self.entry(
                entries,
                branch_id,
                batch.sequence,
                SessionHistoryEntryKind::Assistant,
                label,
            );
            entry.position = end;
            entry.details = reasoning;
            entry.details.extend(batch.into_details());
            self.push(entries, entry);
        } else if let Some(sequence) = reasoning_start {
            let mut entry = self.entry(
                entries,
                branch_id,
                sequence,
                SessionHistoryEntryKind::Other,
                "Reasoning".into(),
            );
            entry.position = None;
            entry.details = reasoning;
            self.push(entries, entry);
        }
        for mut entry in deferred {
            entry.position = end;
            self.push(entries, entry);
        }
    }

    fn apply(
        &mut self,
        entries: &mut Vec<SessionHistoryEntry>,
        branch_id: &str,
        record: &TranscriptRecord,
        archive: &HistoryArchive,
    ) {
        use TranscriptEvent as Event;
        let sequence = record.sequence;
        let other = SessionHistoryEntryKind::Other;
        match &record.event {
            Event::UserMessage { content } => {
                self.finish_reply(entries, branch_id, None);
                self.turn_anchor = None;
                let mut entry = self.entry(
                    entries,
                    branch_id,
                    sequence,
                    SessionHistoryEntryKind::User,
                    content.display_text(),
                );
                entry.user_content = Some(content.clone());
                self.legacy_input = Some(entry.undo_target);
                self.trigger = Some(entries.len());
                self.push(entries, entry);
            }
            Event::TurnStarted(_) => {
                self.finish_reply(entries, branch_id, None);
                let before = self
                    .trigger
                    .take()
                    .map(|i| entries[i].undo_target)
                    .unwrap_or_else(|| self.head.map_or(0, |i| entries[i].sequence));
                self.turn_anchor = Some(before);
                self.legacy_input = None;
            }
            Event::TurnFinalized(_) | Event::TurnInterrupted { .. } => {
                self.finish_reply(entries, branch_id, None);
                self.turn_anchor = None;
                self.legacy_input = None;
                self.trigger = None;
            }
            Event::LlmRequestTelemetry { phase, .. } if phase == "prepared" => {
                self.finish_reply(entries, branch_id, None);
            }
            Event::ReasoningMessage {
                content,
                duration_ms,
            } if !content.is_empty() => {
                self.reply.reasoning_start.get_or_insert(sequence);
                self.reply.reasoning.push(SessionHistoryDetail::Reasoning {
                    content: content.clone(),
                    duration_ms: *duration_ms,
                });
            }
            Event::AssistantTurn(_)
            | Event::AssistantToolCallBatch { .. }
            | Event::AssistantMessage { .. } => {
                if self.reply.batch.declared {
                    self.finish_reply(entries, branch_id, None);
                }
                let (text, reasoning, calls) = match &record.event {
                    Event::AssistantTurn(turn) => (
                        turn.display_text(),
                        turn.display_reasoning(),
                        turn.calls().collect::<Vec<_>>(),
                    ),
                    Event::AssistantToolCallBatch {
                        text,
                        reasoning_content,
                        calls,
                        ..
                    } => (
                        text.clone(),
                        reasoning_content.clone().unwrap_or_default(),
                        calls.iter().collect(),
                    ),
                    Event::AssistantMessage { content } => {
                        (Some(content.clone()), String::new(), Vec::new())
                    }
                    _ => unreachable!(),
                };
                if self.reply.reasoning.is_empty() && !reasoning.is_empty() {
                    self.reply.reasoning_start = Some(sequence);
                    self.reply.reasoning.push(SessionHistoryDetail::Reasoning {
                        content: reasoning,
                        duration_ms: None,
                    });
                }
                if !calls.is_empty() || text.as_ref().is_some_and(|s| !s.is_empty()) {
                    self.reply.batch.declare(
                        sequence,
                        text.filter(|s| !s.is_empty()),
                        calls.into_iter(),
                    );
                }
                if !self.reply.batch.pending() {
                    self.finish_reply(entries, branch_id, Some(sequence));
                }
            }
            Event::ToolCallStarted {
                call_id,
                name,
                args,
            } => {
                self.reply.batch.start(sequence, call_id, name, args);
            }
            Event::ToolCallFinished {
                call_id,
                ok,
                output,
                ..
            } if self.reply.batch.finish(call_id, Some((*ok, output))) => {
                self.finish_reply(entries, branch_id, Some(sequence));
            }
            Event::ToolCallFinished { .. } => {}
            Event::ToolCallCancelled { call_id, .. } if self.reply.batch.finish(call_id, None) => {
                self.finish_reply(entries, branch_id, Some(sequence));
            }
            Event::ToolCallCancelled { .. } => {}
            Event::UserShellFinished {
                command, result, ..
            } => {
                let mut entry = self.entry(
                    entries,
                    branch_id,
                    sequence,
                    other,
                    format!("User shell: {command}"),
                );
                entry.details.push(SessionHistoryDetail::Shell {
                    output: super::restore::format_user_shell_history_text(command, result),
                });
                if self.reply.batch.pending() {
                    self.reply.deferred.push(entry);
                } else {
                    self.push(entries, entry);
                }
            }
            Event::InternalContinuation {
                source: InternalContinuationSource::CompactionReminder,
                ..
            } => {}
            Event::InternalContinuation { text, source } => {
                if matches!(source, InternalContinuationSource::StreamRecovery) {
                    self.finish_reply(entries, branch_id, None);
                }
                let entry = self.entry(entries, branch_id, sequence, other, text.clone());
                if self.reply.batch.pending() {
                    self.reply.deferred.push(entry);
                } else {
                    if self.turn_anchor.is_none() {
                        self.trigger = Some(entries.len());
                    }
                    self.push(entries, entry);
                }
            }
            Event::HistoryApplied(_)
            | Event::ContextCompaction(_)
            | Event::LogicalCheckpoint(_) => {
                let (label, detail) = match &record.event {
                    Event::HistoryApplied(application) => (
                        "History applied",
                        SessionHistoryDetail::compaction(archive, application),
                    ),
                    Event::ContextCompaction(event) => (
                        "Context compacted",
                        SessionHistoryDetail::Compaction {
                            content: event.summary.clone(),
                        },
                    ),
                    Event::LogicalCheckpoint(event) => (
                        "Logical checkpoint",
                        SessionHistoryDetail::Compaction {
                            content: super::checkpoint::render_checkpoint_continuation_v1(event),
                        },
                    ),
                    _ => unreachable!(),
                };
                let mut entry = self.entry(entries, branch_id, sequence, other, label.into());
                entry.position = None;
                entry.details.push(detail);
                self.push(entries, entry);
            }
            Event::Error { message, .. }
            | Event::ContextExperimentReturned {
                summary: message, ..
            } => {
                self.finish_reply(entries, branch_id, None);
                let entry = self.entry(entries, branch_id, sequence, other, message.clone());
                self.push(entries, entry);
            }
            _ => {}
        }
    }
}

pub(crate) fn project_session_history_tree(
    records: &[TranscriptRecord],
) -> Vec<SessionHistoryEntry> {
    let mut entries = Vec::<SessionHistoryEntry>::new();
    let mut branches = BTreeMap::<&str, Branch>::new();
    let mut archive = HistoryArchive::default();
    for record in records {
        match &record.event {
            TranscriptEvent::ContextBranchCreated {
                branch_id,
                parent_branch_id,
                base_sequence,
                ..
            } => {
                let head = entries
                    .iter()
                    .rposition(|entry| {
                        &entry.branch_id == parent_branch_id
                            && entry.position.is_some_and(|end| end <= *base_sequence)
                    })
                    .or_else(|| {
                        branches
                            .get(parent_branch_id.as_str())
                            .and_then(|parent| parent.inherited)
                            .filter(|i| {
                                entries[*i]
                                    .position
                                    .is_some_and(|end| end <= *base_sequence)
                            })
                    });
                branches.insert(
                    branch_id,
                    Branch {
                        head,
                        inherited: head,
                        ..Branch::default()
                    },
                );
            }
            TranscriptEvent::HistoryPublished(publication) => {
                archive
                    .publications
                    .insert(publication.id.clone(), publication.clone());
            }
            _ => {
                let branch = record
                    .context_branch_id
                    .as_deref()
                    .unwrap_or(ROOT_CONTEXT_BRANCH_ID);
                branches
                    .entry(branch)
                    .or_default()
                    .apply(&mut entries, branch, record, &archive);
            }
        }
    }
    for (branch_id, branch) in &mut branches {
        branch.finish_reply(&mut entries, branch_id, None);
    }
    let active = latest_checkout(records)
        .map(|(id, _)| id)
        .unwrap_or(ROOT_CONTEXT_BRANCH_ID);
    let current = match history_navigation_state(records) {
        Some(state) => entries
            .iter()
            .position(|entry| entry.sequence == state.target_sequence && entry.position.is_some())
            .or_else(|| {
                entries
                    .iter()
                    .position(|entry| entry.position == Some(state.target_sequence))
            }),
        None => branches.get(active).and_then(|branch| branch.head),
    };
    if let Some(i) = current {
        entries[i].is_current = true;
    }
    entries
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
    let (active, checkout, target) =
        checkout_position(records).unwrap_or((ROOT_CONTEXT_BRANCH_ID, 0, state.target_sequence));
    if active != branch_id || checkout > navigation {
        return None;
    }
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
            TranscriptEvent::HistoryApplied(_)
            | TranscriptEvent::HistoryPublished(_)
            | TranscriptEvent::ContextCompaction(_)
            | TranscriptEvent::LogicalCheckpoint(_)
            | TranscriptEvent::InternalContinuation {
                source: InternalContinuationSource::CompactionReminder,
                ..
            } => {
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
    checkout_position(records).map(|(branch, revision, _)| (branch, revision))
}

fn checkout_position(records: &[TranscriptRecord]) -> Option<(&str, u64, u64)> {
    records.iter().rev().find_map(|record| match &record.event {
        TranscriptEvent::ContextCheckout {
            branch_id,
            leaf_sequence,
        } => Some((branch_id.as_str(), record.sequence, *leaf_sequence)),
        _ => None,
    })
}

#[cfg(test)]
#[path = "../../tests/internal/projection/session_tree/session_tree_tests.rs"]
mod tests;
