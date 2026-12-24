use super::checkpoint::{render_checkpoint_continuation_v1, render_checkpoint_v1};
use crate::event_store::{LogicalCheckpointSourceSpanV1, TranscriptEvent, TranscriptRecord};
use crate::protocol_frames::analyze_history_items;
use crate::request_builder::HistoryItem;
use crate::runtime_context::SourceSpan;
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
    let mut boundary =
        crate::protocol_frames::canonical_compaction_boundary(&items, requested.min(items.len()))
            .expect("history projection produces protocol-valid boundaries");
    let transcript = crate::protocol_frames::analyze_history_items(&items, None)
        .expect("history projection produces protocol-valid frames");
    if let Some(first_incomplete) = transcript
        .tool_call_groups
        .iter()
        .filter(|group| group.status == crate::protocol_frames::ToolCallGroupStatus::Incomplete)
        .map(|group| group.assistant_index)
        .min()
    {
        boundary = boundary.min(first_incomplete);
    }
    boundary
}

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
    cancelled_call_ids: BTreeSet<String>,
}

impl HistoryProjectionState {
    pub(super) fn apply_record(&mut self, record: &TranscriptRecord) {
        if let TranscriptEvent::SessionRedaction { enabled } = &record.event {
            self.redaction_enabled = *enabled;
            return;
        }
        if let TranscriptEvent::ToolCallCancelled { call_id, .. } = &record.event {
            self.cancelled_call_ids.insert(call_id.clone());
        }
        let mut history = std::mem::take(&mut self.history);
        let mut active_turn_id = self.active_turn_id;
        let mut active_segment_id = self.active_segment_id;
        let archive = &mut self.archive;
        match &record.event {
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
                                "history:{slot}:{}",
                                crate::request_builder::sha256_hex(text.as_bytes())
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
            TranscriptEvent::TurnInterrupted { turn_id } => {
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
        let mut history = self.history.clone();
        place_interleaved_entries_after_their_group(&mut history);
        let cancelled_call_ids = self
            .cancelled_call_ids
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        normalize_incomplete_tool_call_groups(
            &mut history,
            self.active_turn_id,
            &cancelled_call_ids,
        );
        (self.archive.clone(), history)
    }

    fn finish(self) -> Vec<HistoryProjectionEntry> {
        let mut history = self.history;
        place_interleaved_entries_after_their_group(&mut history);
        let cancelled_call_ids = self
            .cancelled_call_ids
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        normalize_incomplete_tool_call_groups(
            &mut history,
            self.active_turn_id,
            &cancelled_call_ids,
        );
        history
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
            TranscriptEvent::TurnInterrupted { turn_id }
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

/// A provider rejects a tool call answered after another item, so a frame the
/// transcript recorded while the group was open moves behind the group.
fn place_interleaved_entries_after_their_group(history: &mut Vec<HistoryProjectionEntry>) {
    let mut pending: BTreeSet<String> = BTreeSet::new();
    let mut deferred: Vec<HistoryProjectionEntry> = Vec::new();
    let mut placed: Vec<HistoryProjectionEntry> = Vec::with_capacity(history.len());
    for entry in history.drain(..) {
        let calls = entry
            .item
            .assistant_calls()
            .map(|call| call.call_id.clone())
            .collect::<Vec<_>>();
        let declaration = (!calls.is_empty()).then_some(calls);
        let closes_group = match &entry.item {
            HistoryItem::ToolOutput { call_id, .. } => pending.remove(call_id.as_str()),
            _ => false,
        };
        if let Some(calls) = declaration {
            // The replaced group can no longer receive an output.
            placed.append(&mut deferred);
            pending.clear();
            pending.extend(calls);
            placed.push(entry);
            continue;
        }
        if matches!(&entry.item, HistoryItem::ToolOutput { .. }) {
            // An undeclared output stays put for the protocol analysis.
            placed.push(entry);
            if closes_group && pending.is_empty() {
                if !deferred.is_empty() {
                    tracing::warn!(
                        frames = deferred.len(),
                        "placed history frames recorded inside an open tool call group after it closed"
                    );
                }
                placed.append(&mut deferred);
            }
            continue;
        }
        if pending.is_empty() {
            placed.push(entry);
        } else {
            deferred.push(entry);
        }
    }
    placed.append(&mut deferred);
    *history = placed;
}

/// Historical tool calls cannot be resumed after a process restart. Remove an
/// incomplete group from the *projection* (never from the append-only
/// transcript), retaining any assistant text as a normal assistant message.
fn normalize_incomplete_tool_call_groups(
    history: &mut Vec<HistoryProjectionEntry>,
    active_turn_id: Option<u64>,
    cancelled_call_ids: &BTreeSet<&str>,
) {
    let items = history
        .iter()
        .map(|entry| entry.item.clone())
        .collect::<Vec<_>>();
    let Ok(protocol) = analyze_history_items(&items, None) else {
        return;
    };
    let incomplete_indexes = protocol
        .tool_call_groups
        .iter()
        .filter(|group| {
            let retains_active_group = active_turn_id.is_some()
                && history[group.assistant_index].turn_id == active_turn_id;
            group.status == crate::protocol_frames::ToolCallGroupStatus::Incomplete
                && !retains_active_group
                && !group
                    .call_ids
                    .iter()
                    .any(|call_id| cancelled_call_ids.contains(call_id.as_str()))
        })
        .flat_map(|group| {
            std::iter::once(group.assistant_index).chain(group.tool_output_indexes.iter().copied())
        })
        .collect::<BTreeSet<_>>();
    let cancelled_group_outputs = protocol
        .tool_call_groups
        .iter()
        .filter(|group| {
            group.status == crate::protocol_frames::ToolCallGroupStatus::Incomplete
                && group
                    .call_ids
                    .iter()
                    .any(|call_id| cancelled_call_ids.contains(call_id.as_str()))
        })
        .map(|group| {
            let output_call_ids = group
                .tool_output_indexes
                .iter()
                .filter_map(|index| match &history[*index].item {
                    HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            (
                group.assistant_index,
                group
                    .call_ids
                    .iter()
                    .filter(|call_id| !output_call_ids.contains(call_id.as_str()))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    if incomplete_indexes.is_empty() && cancelled_group_outputs.is_empty() {
        return;
    }

    let mut normalized = Vec::with_capacity(history.len());
    for (index, entry) in history.drain(..).enumerate() {
        if !incomplete_indexes.contains(&index) {
            normalized.push(entry);
        } else if let Some(text) = entry.item.assistant_text() {
            normalized.push(HistoryProjectionEntry {
                item: HistoryItem::assistant(text),
                source_spans: entry.source_spans,
                turn_id: entry.turn_id,
                segment_id: entry.segment_id,
                origin: entry.origin,
                redaction_eligible: entry.redaction_eligible,
                stable_key: entry.stable_key,
            });
        }
        if let Some(call_ids) = cancelled_group_outputs.get(&index) {
            for call_id in call_ids {
                normalized.push(HistoryProjectionEntry {
                    item: HistoryItem::ToolOutput {
                        call_id: call_id.clone(),
                        output_json: r#"{"status":"cancelled","summary":"user cancelled"}"#.into(),
                        attachments: Vec::new(),
                    },
                    source_spans: Vec::new(),
                    turn_id: None,
                    segment_id: None,
                    origin: HistoryProjectionOrigin::RawTranscript,
                    redaction_eligible: false,
                    stable_key: format!("cancelled:{call_id}"),
                });
            }
        }
    }
    *history = normalized;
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
            source_spans: Vec::new(),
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
    // Committed batches are the protocol authority. Their subsequent lifecycle
    // starts are audit records only and must not create a second group.
    if let TranscriptEvent::ToolCallStarted { call_id, .. } = &record.event
        && tool_call_is_declared_by_incomplete_group(history, call_id)
    {
        return;
    }
    if let Some(item) = super::restore::append_history_item_from_transcript_record(record) {
        // Early execution emits lifecycle starts before the complete assistant
        // batch. Promote that provisional group instead of declaring its calls twice.
        if matches!(
            record.event,
            TranscriptEvent::AssistantTurn(_) | TranscriptEvent::AssistantToolCallBatch { .. }
        ) && item.assistant_has_calls()
            && let Some(previous) = history.last_mut()
            && previous.origin == HistoryProjectionOrigin::ToolCallStart
            && matches!(&previous.item, HistoryItem::AssistantTurn { .. })
            && previous.item.assistant_has_calls()
            && previous.item.assistant_calls().all(|start| {
                item.assistant_calls()
                    .any(|call| call.call_id == start.call_id)
            })
        {
            previous.item = item;
            previous
                .source_spans
                .extend(source_spans_for_history_record(record));
            previous.origin = HistoryProjectionOrigin::RawTranscript;
            previous.stable_key = format!("raw:{}", record.sequence);
            return;
        }
        // Legacy transcripts have one start record per call. Consecutive starts
        // are one assistant response until a result is appended.
        if matches!(record.event, TranscriptEvent::ToolCallStarted { .. })
            && item.assistant_has_calls()
            && let Some(previous) = history.last_mut()
            && let HistoryItem::AssistantTurn {
                parts: previous_parts,
            } = &mut previous.item
            && previous_parts
                .iter()
                .any(|part| matches!(part, crate::protocol_frames::AssistantPart::ToolCall(_)))
        {
            let calls = item.assistant_calls().cloned().collect::<Vec<_>>();
            previous_parts.extend(
                calls
                    .into_iter()
                    .map(crate::protocol_frames::AssistantPart::ToolCall),
            );
            previous
                .source_spans
                .extend(source_spans_for_history_record(record));
            return;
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

fn tool_call_is_declared_by_incomplete_group(
    history: &[HistoryProjectionEntry],
    call_id: &str,
) -> bool {
    let Some(assistant_index) = history
        .iter()
        .rposition(|entry| entry.item.assistant_has_calls())
    else {
        return false;
    };
    if !history[assistant_index]
        .item
        .assistant_calls()
        .any(|call| call.call_id == call_id)
    {
        return false;
    }
    !history[assistant_index + 1..].iter().any(|entry| {
        matches!(&entry.item, HistoryItem::ToolOutput { call_id: output_call_id, .. } if output_call_id == call_id)
    })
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
) -> Option<crate::fake::FakeClient> {
    let mut client = None;
    for record in records {
        if let TranscriptEvent::FakeClientChanged { new_client, .. } = &record.event {
            client = *new_client;
        }
    }
    client
}

pub(crate) fn restore_latest_permission_mode_projection(
    records: &[TranscriptRecord],
) -> Option<String> {
    let mut mode = None;
    for record in records {
        if let TranscriptEvent::PermissionModeChanged { new_mode, .. } = &record.event {
            mode = Some(new_mode.clone());
        }
    }
    mode
}

pub(crate) fn restore_latest_reasoning_effort_projection(
    records: &[TranscriptRecord],
    model_id: &str,
) -> Option<crate::request_builder::ModelReasoningEffort> {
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
            TranscriptEvent::TurnInterrupted { turn_id } => *turn_id,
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
