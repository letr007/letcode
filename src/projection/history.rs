use super::checkpoint::{render_checkpoint_continuation_v1, render_checkpoint_v1};
use crate::event_store::{LogicalCheckpointSourceSpanV1, TranscriptEvent, TranscriptRecord};
use crate::projection::protocol_frames::ProtocolItem as HistoryItem;
use crate::projection::protocol_frames::analyze_history_items;
use crate::projection::runtime_context::SourceSpan;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub(super) struct HistoryProjectionEntry {
    pub(super) item: HistoryItem,
    /// The exact raw source bindings for this projected item.
    pub(super) source_spans: Vec<SourceSpan>,
    pub(super) turn_id: Option<u64>,
    pub(super) segment_id: Option<u64>,
    pub(super) origin: HistoryProjectionOrigin,
    pub(super) redaction_eligible: bool,
    pub(super) stable_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryProjectionOrigin {
    RawTranscript,
    ToolCallStart,
    ToolCallCancellation,
    CompactionSummary,
    CompactionContinuation,
    LogicalCheckpointSummary,
    LogicalCheckpointContinuation,
}

/// Normalize legacy persisted compaction boundaries by clamping, canonicalizing
/// tool-call groups, and retaining incomplete groups. Projection stays tolerant
/// so historical records remain replayable.
pub(super) fn normalize_compaction_tail_start(
    history: &[HistoryProjectionEntry],
    requested: usize,
) -> usize {
    let items = history
        .iter()
        .map(|entry| entry.item.clone())
        .collect::<Vec<_>>();
    let mut boundary = crate::projection::protocol_frames::canonical_compaction_boundary(
        &items,
        requested.min(items.len()),
    )
    .expect("history projection produces protocol-valid boundaries");
    let transcript = crate::projection::protocol_frames::analyze_history_items(&items, None)
        .expect("history projection produces protocol-valid frames");
    if let Some(first_incomplete) = transcript
        .tool_call_groups
        .iter()
        .filter(|group| {
            group.status == crate::projection::protocol_frames::ToolCallGroupStatus::Incomplete
        })
        .map(|group| group.assistant_index)
        .min()
    {
        boundary = boundary.min(first_incomplete);
    }
    boundary
}

#[cfg(test)]
pub(crate) fn restore_session_history_projection(records: &[TranscriptRecord]) -> Vec<HistoryItem> {
    restore_history_projection(records)
        .into_iter()
        .map(|entry| entry.item)
        .collect()
}

#[derive(Debug, Clone, Default)]
pub(super) struct HistoryProjectionState {
    history: Vec<HistoryProjectionEntry>,
    redaction_enabled: bool,
    active_turn_id: Option<u64>,
    active_segment_id: Option<u64>,
    archive: crate::event_store::HistoryArchive,
    cancellation_sources: BTreeSet<String>,
}

impl HistoryProjectionState {
    pub(super) fn apply_record(&mut self, record: &TranscriptRecord) {
        if let TranscriptEvent::SessionRedaction { enabled } = &record.event {
            self.redaction_enabled = *enabled;
            return;
        }
        let mut history = std::mem::take(&mut self.history);
        let mut active_turn_id = self.active_turn_id;
        let mut active_segment_id = self.active_segment_id;
        let archive = &mut self.archive;
        match &record.event {
            TranscriptEvent::ToolCallCancelled { call_id, .. } => {
                if pending_call(&history, active_turn_id, call_id) {
                    let mut output = cancelled_output(call_id);
                    output.source_spans = source_spans_for_history_record(record);
                    output.turn_id = active_turn_id;
                    output.segment_id = active_segment_id;
                    if !self.cancellation_sources.insert(call_id.clone()) {
                        output.stable_key = format!("raw:{}", record.sequence);
                    }
                    history.push(output);
                }
            }
            TranscriptEvent::TurnStarted(event) => {
                if let Some(previous) = history.last_mut()
                    && matches!(
                        previous.item,
                        HistoryItem::UserMessage { .. } | HistoryItem::InternalContinuation { .. }
                    )
                    && previous.origin == HistoryProjectionOrigin::RawTranscript
                {
                    previous.turn_id = Some(event.turn_id);
                    previous.segment_id = Some(0);
                }
                active_turn_id = Some(event.turn_id);
                active_segment_id = Some(0);
            }
            TranscriptEvent::HistoryPublished(publication) => {
                archive
                    .publish(publication.clone())
                    .expect("validated history publication");
            }
            TranscriptEvent::HistoryApplied(application) => {
                archive
                    .apply(application.clone())
                    .expect("validated history application");
                // The retired prefix is contiguous in provider order, not in record order.
                let covered: BTreeSet<String> = application
                    .publication_ids
                    .iter()
                    .map(|id| {
                        archive
                            .publications
                            .get(id)
                            .expect("validated history publication")
                    })
                    .flat_map(|publication| publication.source_ids.iter().cloned())
                    .collect();
                // Prior summaries are superseded by the re-rendered baseline and legacy_summary.
                let is_retired = |entry: &HistoryProjectionEntry| {
                    matches!(entry.item, HistoryItem::ContextSummary { .. })
                        || covered.contains(&entry.stable_key)
                };
                let retired_spans = merge_source_spans(
                    history
                        .iter()
                        .filter(|entry| is_retired(entry))
                        .flat_map(|entry| entry.source_spans.iter().copied()),
                );
                history.retain(|entry| !is_retired(entry));
                let mut baseline = archive.render(&application.baseline);
                if let Some(legacy) = &application.legacy_summary {
                    baseline = format!("{legacy}\n\n{baseline}");
                }
                let baseline_facts = archive.render_facts(&application.baseline_fact_ids);
                if !baseline_facts.is_empty() {
                    baseline.push_str(&format!("\n\nProject facts (historical observations, subject to later corrections):\n{baseline_facts}"));
                }
                let mut delta = archive.render(&application.delta);
                let delta_facts = archive.render_facts(&application.delta_fact_ids);
                if !delta_facts.is_empty() {
                    delta.push_str(&format!("\n\nFact updates:\n{delta_facts}"));
                }
                if !application.withdrawn_fact_ids.is_empty() {
                    delta.push_str(&format!(
                        "\n\nWithdrawn facts: {}",
                        application.withdrawn_fact_ids.join(", ")
                    ));
                }
                let mut compacted = Vec::new();
                for (slot, text) in [("baseline", baseline), ("delta", delta)] {
                    if !text.trim().is_empty() {
                        compacted.push(HistoryProjectionEntry {
                            stable_key: format!(
                                "history:{slot}:{:x}",
                                Sha256::digest(text.as_bytes())
                            ),
                            item: HistoryItem::context_summary(format!(
                                "[Session history]\n{text}"
                            )),
                            source_spans: retired_spans.clone(),
                            turn_id: None,
                            segment_id: None,
                            origin: HistoryProjectionOrigin::CompactionSummary,
                            redaction_eligible: self.redaction_enabled,
                        });
                    }
                }
                // Even an entirely archived selection needs a retirement anchor.
                if compacted.is_empty() {
                    compacted.push(HistoryProjectionEntry {
                        stable_key: format!("history:archive:{}", record.sequence),
                        item: HistoryItem::context_summary(
                            "[Session history]\nEarlier work is archived; use context__search to retrieve it.",
                        ),
                        source_spans: retired_spans,
                        turn_id: None,
                        segment_id: None,
                        origin: HistoryProjectionOrigin::CompactionSummary,
                            redaction_eligible: self.redaction_enabled,
                    });
                }
                compacted.append(&mut history);
                history = compacted;
            }
            TranscriptEvent::ContextCompaction(event) => {
                // The boundary math below needs protocol-valid frames.
                place_interleaved_entries_after_their_group(&mut history);
                // Modern compactions carry a durable anchor from the exact
                // pre-event projection. A missing anchor means no raw suffix.
                // Legacy index records remain tolerant during replay.
                let tail_start = match &event.first_kept_entry_id {
                    Some(first_kept_entry_id) => history
                        .iter()
                        .position(|entry| entry.stable_key == *first_kept_entry_id)
                        .expect("validated modern first_kept_entry_id exists in pre-compaction projection"),
                    None if event.tail_start_index.is_none() => history.len(),
                    None => normalize_compaction_tail_start(
                        &history,
                        event.tail_start_index.expect("legacy tail_start_index is present"),
                    ),
                };
                // Legacy index records replay their historical split-turn
                // layout, including a preserved active user for checkpoint
                // continuations. Modern anchor records retire the entire prefix.
                let preserved_user_index = event
                    .tail_start_index
                    .is_some()
                    .then(|| {
                        active_turn_id
                            .and_then(|turn_id| {
                                history.iter().position(|entry| {
                                    entry.turn_id == Some(turn_id)
                                        && matches!(entry.item, HistoryItem::UserMessage { .. })
                                })
                            })
                            .filter(|index| *index < tail_start)
                    })
                    .flatten();
                let retired_spans = merge_source_spans(
                    history
                        .iter()
                        .enumerate()
                        .take(tail_start)
                        .filter(|(index, _)| Some(*index) != preserved_user_index)
                        .flat_map(|(_, entry)| entry.source_spans.iter().copied()),
                );
                let preserved_user = preserved_user_index.map(|index| history[index].clone());
                let mut compacted = Vec::with_capacity(
                    1 + usize::from(preserved_user.is_some())
                        + history.len().saturating_sub(tail_start),
                );
                compacted.push(HistoryProjectionEntry {
                    item: HistoryItem::context_summary(event.summary.clone()),
                    source_spans: retired_spans.clone(),
                    turn_id: None,
                    segment_id: None,
                    origin: HistoryProjectionOrigin::CompactionSummary,
                    redaction_eligible: self.redaction_enabled,
                    stable_key: format!("compaction:{}", record.sequence),
                });
                if let Some(user) = preserved_user {
                    compacted.push(user);
                }
                if let Some(checkpoint) = &event.checkpoint {
                    // Legacy checkpoint records preserve their historical
                    // continuation replay semantics. Modern events never carry
                    // checkpoints and therefore never introduce this frame.
                    let continuation_source = vec![
                        SourceSpan::new(record.sequence, record.sequence)
                            .expect("single compaction record source span is valid"),
                    ];
                    compacted.push(HistoryProjectionEntry {
                        item: HistoryItem::internal_continuation(checkpoint.continuation.clone()),
                        source_spans: continuation_source,
                        turn_id: preserved_user_index.and(active_turn_id),
                        segment_id: preserved_user_index.and(active_segment_id),
                        origin: HistoryProjectionOrigin::CompactionContinuation,
                        redaction_eligible: self.redaction_enabled,
                        stable_key: format!("compaction:{}:continuation", record.sequence),
                    });
                }
                compacted.extend(history.drain(tail_start..));
                history = compacted;
            }
            TranscriptEvent::LogicalCheckpoint(event) => {
                // Public compatibility restore entry points validate replacement
                // events before reaching this projection.
                let closed =
                    active_segment_id.expect("validated logical checkpoint has active segment");
                let closure = checkpoint_spans_to_compaction(&event.covered_source_spans);
                history.retain(|entry| {
                    !(entry.turn_id == active_turn_id && entry.segment_id == Some(closed))
                });
                let source = vec![
                    SourceSpan::new(record.sequence, record.sequence)
                        .expect("single record source span is valid"),
                ];
                history.push(HistoryProjectionEntry {
                    item: HistoryItem::context_summary(
                        render_checkpoint_v1(event).expect("validated logical checkpoint renders"),
                    ),
                    source_spans: source.clone(),
                    turn_id: active_turn_id,
                    segment_id: Some(event.segment_id),
                    origin: HistoryProjectionOrigin::LogicalCheckpointSummary,
                    redaction_eligible: self.redaction_enabled,
                    stable_key: format!("{}:summary", event.checkpoint_id),
                });
                history.push(HistoryProjectionEntry {
                    item: HistoryItem::InternalContinuation {
                        text: render_checkpoint_continuation_v1(event),
                    },
                    source_spans: source,
                    turn_id: active_turn_id,
                    segment_id: Some(event.segment_id),
                    origin: HistoryProjectionOrigin::LogicalCheckpointContinuation,
                    redaction_eligible: self.redaction_enabled,
                    stable_key: format!("{}:continuation", event.checkpoint_id),
                });
                active_segment_id = Some(event.segment_id);
                let _ = closure;
            }
            TranscriptEvent::TurnInterrupted { turn_id, .. } => {
                if active_turn_id.is_none() || turn_id.is_none() || *turn_id == active_turn_id {
                    close_interrupted_turn(&mut history, record.sequence);
                    active_turn_id = None;
                    active_segment_id = None;
                }
            }
            TranscriptEvent::TurnFinalized(event) if event.outcome == "interrupted" => {
                if Some(event.turn_id) == active_turn_id {
                    close_interrupted_turn(&mut history, record.sequence);
                    active_turn_id = None;
                    active_segment_id = None;
                }
            }
            TranscriptEvent::TurnFinalized(event) if Some(event.turn_id) == active_turn_id => {
                active_turn_id = None;
                active_segment_id = None;
            }
            _ => append_history_projection_entry_from_transcript_record(
                &mut history,
                record,
                active_turn_id,
                active_segment_id,
                self.redaction_enabled,
            ),
        }
        self.history = history;
        self.active_turn_id = active_turn_id;
        self.active_segment_id = active_segment_id;
    }

    pub(super) fn snapshot(
        &self,
    ) -> (
        crate::event_store::HistoryArchive,
        Vec<HistoryProjectionEntry>,
    ) {
        (
            self.archive.clone(),
            normalized_history(
                self.history.clone(),
                HistoryTarget::Session(self.active_turn_id),
            ),
        )
    }

    fn finish(self) -> Vec<HistoryProjectionEntry> {
        normalized_history(self.history, HistoryTarget::Session(self.active_turn_id))
    }
}

pub(super) fn restore_history_projection(
    records: &[TranscriptRecord],
) -> Vec<HistoryProjectionEntry> {
    let mut state = HistoryProjectionState::default();
    for record in records {
        state.apply_record(record);
    }
    state.finish()
}

pub(crate) fn project_side_history(
    records: &[TranscriptRecord],
    cursor: super::SessionContextCursor,
) -> anyhow::Result<Vec<super::protocol_frames::ProtocolFrame>> {
    use super::protocol_frames::{ProtocolFrame, RuntimeFrameProvenance, RuntimeSource};

    let mut state = HistoryProjectionState::default();
    for record in &super::resolve_branch_records(records, cursor)? {
        state.apply_record(record);
    }
    // The parent can still finish a tool group; the frozen copy cannot.
    let entries = normalized_history(state.history, HistoryTarget::Side);
    Ok(entries
        .into_iter()
        .filter(|entry| !matches!(entry.item, HistoryItem::InternalContinuation { .. }))
        .enumerate()
        .map(|(history_index, entry)| ProtocolFrame {
            runtime_frame_id: None,
            source_provenance: Some(
                RuntimeFrameProvenance::new(RuntimeSource::Derived)
                    .with_source_id(format!("parent:{}", entry.stable_key))
                    .with_redaction_eligible(entry.redaction_eligible),
            ),
            history_index,
            item: entry.item,
        })
        .collect())
}

pub(super) fn active_turn_segment_from_lifecycle_records(
    records: &[TranscriptRecord],
) -> Option<(u64, u64)> {
    let mut active = None;
    for record in records {
        match &record.event {
            TranscriptEvent::TurnStarted(event) => active = Some((event.turn_id, 0)),
            TranscriptEvent::LogicalCheckpoint(event)
                if active.map(|pair| pair.0) == Some(event.turn_id) =>
            {
                active = Some((event.turn_id, event.segment_id))
            }
            TranscriptEvent::TurnInterrupted { turn_id, .. }
                if active.is_none()
                    || turn_id.is_none()
                    || active.map(|pair| pair.0) == *turn_id =>
            {
                active = None
            }
            TranscriptEvent::TurnFinalized(event)
                if active.map(|pair| pair.0) == Some(event.turn_id) =>
            {
                active = None
            }
            _ => {}
        }
    }
    active
}

pub(super) fn checkpoint_spans_to_compaction(
    spans: &[LogicalCheckpointSourceSpanV1],
) -> Vec<SourceSpan> {
    spans
        .iter()
        .map(|span| SourceSpan::new(span.start_sequence, span.end_sequence))
        .collect::<anyhow::Result<_>>()
        .expect("validated logical checkpoint source spans")
}

pub(super) fn checkpoint_spans_from_history(
    entries: &[&HistoryProjectionEntry],
) -> Vec<LogicalCheckpointSourceSpanV1> {
    let mut spans = entries
        .iter()
        .flat_map(|entry| entry.source_spans.iter())
        .map(|span| LogicalCheckpointSourceSpanV1 {
            start_sequence: span.start_sequence,
            end_sequence: span.end_sequence,
        })
        .collect::<Vec<_>>();
    spans.sort_by_key(|span| (span.start_sequence, span.end_sequence));
    let mut merged: Vec<LogicalCheckpointSourceSpanV1> = Vec::new();
    for span in spans {
        if let Some(last) = merged.last_mut()
            && span.start_sequence <= last.end_sequence.saturating_add(1)
        {
            last.end_sequence = last.end_sequence.max(span.end_sequence);
        } else {
            merged.push(span);
        }
    }
    merged
}

fn place_interleaved_entries_after_their_group(history: &mut Vec<HistoryProjectionEntry>) {
    let mut pending = BTreeSet::new();
    let mut deferred = Vec::new();
    let mut placed = Vec::with_capacity(history.len());
    for entry in history.drain(..) {
        match &entry.item {
            HistoryItem::ToolOutput { call_id, .. } => {
                pending.remove(call_id);
                placed.push(entry);
                if pending.is_empty() {
                    placed.append(&mut deferred);
                }
            }
            HistoryItem::InternalContinuation { .. } | HistoryItem::UserShell { .. }
                if !pending.is_empty() =>
            {
                deferred.push(entry);
            }
            _ => {
                placed.append(&mut deferred);
                pending.clear();
                pending.extend(
                    entry
                        .item
                        .assistant_calls()
                        .map(|call| call.call_id.clone()),
                );
                placed.push(entry);
            }
        }
    }
    placed.append(&mut deferred);
    *history = placed;
}

fn cancelled_output(call_id: &str) -> HistoryProjectionEntry {
    HistoryProjectionEntry {
        item: HistoryItem::ToolOutput {
            call_id: call_id.to_owned(),
            output_json: r#"{"status":"cancelled","summary":"user cancelled"}"#.into(),
            attachments: Vec::new(),
        },
        source_spans: Vec::new(),
        turn_id: None,
        segment_id: None,
        origin: HistoryProjectionOrigin::ToolCallCancellation,
        redaction_eligible: false,
        stable_key: format!("cancelled:{call_id}"),
    }
}

enum HistoryTarget {
    Session(Option<u64>),
    Side,
}

fn normalized_history(
    mut history: Vec<HistoryProjectionEntry>,
    target: HistoryTarget,
) -> Vec<HistoryProjectionEntry> {
    place_interleaved_entries_after_their_group(&mut history);
    let items = history
        .iter()
        .map(|entry| entry.item.clone())
        .collect::<Vec<_>>();
    let Ok(protocol) = analyze_history_items(&items, None) else {
        return history;
    };
    let mut incomplete_indexes = BTreeSet::new();
    let mut cancelled_group_outputs = BTreeMap::new();
    for group in protocol.tool_call_groups {
        if group.status != crate::projection::protocol_frames::ToolCallGroupStatus::Incomplete
            || matches!(target, HistoryTarget::Session(Some(turn_id)) if history[group.assistant_index].turn_id == Some(turn_id))
        {
            continue;
        }
        if matches!(target, HistoryTarget::Side)
            && !group.tool_output_indexes.is_empty()
            && let HistoryItem::AssistantTurn { parts } = &mut history[group.assistant_index].item
        {
            use super::protocol_frames::AssistantPart;
            let completed = group
                .tool_output_indexes
                .iter()
                .filter_map(|&index| match &items[index] {
                    HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            parts.retain(|part| !matches!(part, AssistantPart::ToolCall(call) if !completed.contains(call.call_id.as_str())));
            continue;
        }
        if group
            .tool_output_indexes
            .iter()
            .any(|&index| history[index].origin == HistoryProjectionOrigin::ToolCallCancellation)
        {
            let output_ids = group
                .tool_output_indexes
                .iter()
                .filter_map(|&index| match &history[index].item {
                    HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            let missing = group
                .call_ids
                .iter()
                .filter(|id| !output_ids.contains(id.as_str()))
                .map(|id| cancelled_output(id))
                .collect::<Vec<_>>();
            cancelled_group_outputs.insert(group.assistant_index, missing);
        } else {
            incomplete_indexes.insert(group.assistant_index);
            incomplete_indexes.extend(group.tool_output_indexes);
        }
    }
    if incomplete_indexes.is_empty() && cancelled_group_outputs.is_empty() {
        return history;
    }
    let mut normalized = Vec::with_capacity(history.len());
    for (index, entry) in history.into_iter().enumerate() {
        if !incomplete_indexes.contains(&index) {
            normalized.push(entry);
        } else if let Some(text) = entry.item.assistant_text() {
            normalized.push(HistoryProjectionEntry {
                item: HistoryItem::assistant(text),
                ..entry
            });
        }
        if let Some(outputs) = cancelled_group_outputs.remove(&index) {
            normalized.extend(outputs);
        }
    }
    normalized
}

fn close_interrupted_turn(history: &mut Vec<HistoryProjectionEntry>, sequence: u64) {
    let Some(last_conversation_item) = history.iter().rfind(|item| {
        matches!(
            &item.item,
            HistoryItem::UserMessage { .. }
                | HistoryItem::InternalContinuation { .. }
                | HistoryItem::ContextSummary { .. }
        ) || (matches!(&item.item, HistoryItem::AssistantTurn { .. })
            && !item.item.assistant_has_calls())
    }) else {
        return;
    };

    if matches!(
        &last_conversation_item.item,
        HistoryItem::UserMessage { .. } | HistoryItem::InternalContinuation { .. }
    ) || (matches!(
        &last_conversation_item.item,
        HistoryItem::AssistantTurn { .. }
    ) && last_conversation_item.item.assistant_has_calls())
    {
        history.push(HistoryProjectionEntry {
            item: HistoryItem::assistant(String::new()),
            source_spans: vec![
                SourceSpan::new(sequence, sequence).expect("single interruption record"),
            ],
            turn_id: None,
            segment_id: None,
            origin: HistoryProjectionOrigin::RawTranscript,
            redaction_eligible: false,
            stable_key: format!("interruption-close:{sequence}"),
        });
    }
}

fn append_history_projection_entry_from_transcript_record(
    history: &mut Vec<HistoryProjectionEntry>,
    record: &TranscriptRecord,
    active_turn_id: Option<u64>,
    active_segment_id: Option<u64>,
    redaction_enabled: bool,
) {
    if let TranscriptEvent::ToolCallStarted { call_id, .. } = &record.event
        && pending_call(history, active_turn_id, call_id)
    {
        return;
    }
    if let Some(item) = super::restore::append_history_item_from_transcript_record(record) {
        if item.assistant_has_calls()
            && let Some(previous) = history.iter_mut().rfind(|entry| {
                !matches!(
                    entry.item,
                    HistoryItem::UserShell { .. } | HistoryItem::InternalContinuation { .. }
                )
            })
            && previous.turn_id == active_turn_id
            && previous.origin == HistoryProjectionOrigin::ToolCallStart
        {
            if matches!(record.event, TranscriptEvent::ToolCallStarted { .. }) {
                if let HistoryItem::AssistantTurn { parts } = &mut previous.item {
                    parts.extend(
                        item.assistant_calls()
                            .cloned()
                            .map(crate::projection::protocol_frames::AssistantPart::ToolCall),
                    );
                }
                previous
                    .source_spans
                    .extend(source_spans_for_history_record(record));
                return;
            }
            if previous.item.assistant_calls().all(|start| {
                item.assistant_calls()
                    .any(|call| call.call_id == start.call_id)
            }) {
                previous.item = item;
                previous
                    .source_spans
                    .extend(source_spans_for_history_record(record));
                previous.origin = HistoryProjectionOrigin::RawTranscript;
                previous.stable_key = format!("raw:{}", record.sequence);
                return;
            }
        }
        history.push(HistoryProjectionEntry {
            item,
            source_spans: source_spans_for_history_record(record),
            turn_id: active_turn_id,
            segment_id: active_segment_id,
            origin: if matches!(record.event, TranscriptEvent::ToolCallStarted { .. }) {
                HistoryProjectionOrigin::ToolCallStart
            } else {
                HistoryProjectionOrigin::RawTranscript
            },
            redaction_eligible: redaction_enabled,
            stable_key: format!("raw:{}", record.sequence),
        });
    }
}

fn pending_call(
    history: &[HistoryProjectionEntry],
    active_turn_id: Option<u64>,
    call_id: &str,
) -> bool {
    for entry in history.iter().rev() {
        match &entry.item {
            HistoryItem::ToolOutput {
                call_id: completed, ..
            } if completed == call_id => return false,
            HistoryItem::UserShell { .. }
            | HistoryItem::InternalContinuation { .. }
            | HistoryItem::ToolOutput { .. } => continue,
            _ => {
                return entry.turn_id == active_turn_id
                    && entry
                        .item
                        .assistant_calls()
                        .any(|call| call.call_id == call_id);
            }
        }
    }
    false
}

fn source_spans_for_history_record(record: &TranscriptRecord) -> Vec<SourceSpan> {
    match &record.event {
        TranscriptEvent::UserMessage { .. }
        | TranscriptEvent::AssistantTurn(_)
        | TranscriptEvent::AssistantMessage { .. }
        | TranscriptEvent::AssistantToolCallBatch { .. }
        | TranscriptEvent::InternalContinuation { .. }
        | TranscriptEvent::ToolCallStarted { .. }
        | TranscriptEvent::ToolCallFinished { .. }
        | TranscriptEvent::ToolCallCancelled { .. }
        | TranscriptEvent::UserShellFinished { .. }
        | TranscriptEvent::ContextExperimentReturned { .. } => {
            vec![
                SourceSpan::new(record.sequence, record.sequence)
                    .expect("single record source span is valid"),
            ]
        }
        _ => Vec::new(),
    }
}

pub(super) fn merge_source_spans(spans: impl IntoIterator<Item = SourceSpan>) -> Vec<SourceSpan> {
    let mut spans = spans.into_iter().collect::<Vec<_>>();
    spans.sort_by_key(|span| (span.start_sequence, span.end_sequence));
    let mut merged: Vec<SourceSpan> = Vec::new();
    for span in spans {
        if let Some(last) = merged.last_mut()
            && span.start_sequence <= last.end_sequence.saturating_add(1)
        {
            last.end_sequence = last.end_sequence.max(span.end_sequence);
        } else {
            merged.push(span);
        }
    }
    merged
}

pub(crate) fn restore_latest_model_projection(records: &[TranscriptRecord]) -> Option<String> {
    let mut model = None;
    for record in records {
        match &record.event {
            TranscriptEvent::SessionStarted { model: started } => model = Some(started.clone()),
            TranscriptEvent::ModelChanged { new_model, .. } => model = Some(new_model.clone()),
            _ => {}
        }
    }
    model
}

pub(crate) fn restore_latest_fake_client_projection(
    records: &[TranscriptRecord],
) -> Option<crate::model::fake::FakeClient> {
    let mut client = None;
    for record in records {
        if let TranscriptEvent::FakeClientChanged { new_client, .. } = &record.event {
            client = *new_client;
        }
    }
    client
}

pub(crate) fn restore_latest_fast_mode(
    records: &[TranscriptRecord],
    model_id: &str,
) -> Option<Option<crate::model::service_tier::FastModeTier>> {
    records.iter().rev().find_map(|record| match &record.event {
        TranscriptEvent::FastModeChanged {
            model_id: recorded_model,
            tier,
        } if recorded_model == model_id => Some(*tier),
        _ => None,
    })
}

pub(crate) fn restore_latest_reasoning_effort_projection(
    records: &[TranscriptRecord],
    model_id: &str,
) -> Option<crate::model::ModelReasoningEffort> {
    records.iter().rev().find_map(|record| match &record.event {
        TranscriptEvent::ReasoningEffortChanged {
            model_id: recorded_model,
            effort,
        } if recorded_model == model_id => Some(effort.clone()),
        _ => None,
    })
}

pub(crate) fn restore_max_turn_id_projection(records: &[TranscriptRecord]) -> u64 {
    records
        .iter()
        .filter_map(|record| match &record.event {
            TranscriptEvent::TurnStarted(event) => Some(event.turn_id),
            TranscriptEvent::ToolExecutionSummary(event) => Some(event.turn_id),
            TranscriptEvent::TurnFinalized(event) => Some(event.turn_id),
            TranscriptEvent::TurnInterrupted { turn_id, .. } => *turn_id,
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

pub(crate) fn raw_protocol_source_entries(
    records: &[TranscriptRecord],
) -> Vec<(String, HistoryItem)> {
    let raw: Vec<_> = records
        .iter()
        .filter(|r| {
            !matches!(
                r.event,
                TranscriptEvent::ContextCompaction(_)
                    | TranscriptEvent::HistoryApplied(_)
                    | TranscriptEvent::LogicalCheckpoint(_)
            )
        })
        .cloned()
        .collect();
    let mut entries = restore_history_projection(&raw);
    entries.extend(restore_history_projection(records));
    let mut seen = std::collections::BTreeSet::new();
    entries
        .into_iter()
        .filter(|e| seen.insert(e.stable_key.clone()))
        .map(|e| (e.stable_key, e.item))
        .collect()
}
