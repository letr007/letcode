use super::checkpoint::validate_logical_checkpoint_record;
use super::history::{HistoryProjectionEntry, HistoryProjectionState};
use super::{
    SessionContextCursor, branch, resolve_branch_context, restore_history_projection,
    runtime_projection_records,
};
use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord};
use crate::projection::protocol_frames::ProtocolItem as HistoryItem;
use anyhow::ensure;

/// Resolves each branch tip and validates the replacement events visible on
/// any of them. Each event's validation depends only on the event and the
/// complete journal, so events shared by several branches are checked once.
pub(crate) fn validated_branch_tip_records(
    session_id: &str,
    records: &[TranscriptRecord],
    branch_ids: &[String],
) -> anyhow::Result<Vec<Vec<TranscriptRecord>>> {
    let mut visible_sequences = std::collections::BTreeSet::new();
    let mut branch_records = Vec::with_capacity(branch_ids.len());
    for branch_id in branch_ids {
        let resolved = branch::resolve_branch_path(
            records,
            SessionContextCursor {
                branch_id: Some(branch_id.clone()),
                leaf_sequence: None,
            },
            false,
        )?;
        visible_sequences.extend(
            runtime_projection_records(records, &resolved)
                .iter()
                .filter(|record| is_replacement_event(&record.event))
                .map(|record| record.sequence),
        );
        branch_records.push(resolved.records);
    }
    let visible: Vec<_> = records
        .iter()
        .filter(|record| visible_sequences.contains(&record.sequence))
        .cloned()
        .collect();
    validate_projection_events(session_id, records, &visible)?;
    Ok(branch_records)
}

fn is_replacement_event(event: &TranscriptEvent) -> bool {
    matches!(
        event,
        TranscriptEvent::ContextCompaction(_)
            | TranscriptEvent::HistoryPublished(_)
            | TranscriptEvent::HistoryApplied(_)
            | TranscriptEvent::LogicalCheckpoint(_)
    )
}

/// Immutable, branch-aware input for validating one pre-append compaction.
pub(crate) struct ContextCompactionValidationScope<'a> {
    records: std::borrow::Cow<'a, [TranscriptRecord]>,
    scope_checkout_sequence: Option<u64>,
    actual_append_branch_id: Option<String>,
}

impl ContextCompactionValidationScope<'_> {
    pub(crate) fn selected_history_records(&self) -> &[TranscriptRecord] {
        &self.records
    }

    /// Root content retains the journal's canonical global (`None`) scope.
    pub(crate) fn checkout_revision(&self) -> u64 {
        self.scope_checkout_sequence.unwrap_or(0)
    }

    pub(crate) fn actual_append_branch_id(&self) -> &Option<String> {
        &self.actual_append_branch_id
    }
}

pub(crate) fn context_compaction_validation_scope(
    records: &[TranscriptRecord],
    expected_frontier: u64,
    cursor: SessionContextCursor,
) -> anyhow::Result<ContextCompactionValidationScope<'_>> {
    debug_assert!(
        records
            .windows(2)
            .all(|window| window[0].sequence < window[1].sequence),
        "transcript records are expected in sequence order"
    );
    let frontier_index = records.partition_point(|record| record.sequence <= expected_frontier);
    let journal_records = &records[..frontier_index];
    ensure!(
        journal_records
            .last()
            .map(|record| record.sequence)
            .unwrap_or(0)
            == expected_frontier,
        "context compaction journal frontier does not match committed transcript"
    );
    let root_scope = cursor
        .branch_id
        .as_deref()
        .is_none_or(|branch_id| branch_id == ROOT_CONTEXT_BRANCH_ID);
    if root_scope
        && journal_records.iter().all(|record| {
            record.context_branch_id.is_none() && !record.event.is_context_branch_metadata()
        })
    {
        return Ok(ContextCompactionValidationScope {
            records: std::borrow::Cow::Borrowed(journal_records),
            scope_checkout_sequence: None,
            actual_append_branch_id: None,
        });
    }
    let resolved = resolve_branch_context(journal_records, cursor)?;
    let actual_append_branch_id =
        (resolved.branch_id != ROOT_CONTEXT_BRANCH_ID).then(|| resolved.branch_id.clone());
    Ok(ContextCompactionValidationScope {
        records: std::borrow::Cow::Owned(resolved.records),
        scope_checkout_sequence: resolved.scope_checkout_sequence,
        actual_append_branch_id,
    })
}

/// Context-only projections validate their complete journal before applying
/// replacement events. Selected branch content must use the explicit
/// unvalidated projection path after its complete journal has been validated.
#[cfg(test)]
pub(crate) fn validate_context_projection_events(
    records: &[TranscriptRecord],
) -> anyhow::Result<()> {
    resolve_branch_context(
        records,
        SessionContextCursor {
            branch_id: None,
            leaf_sequence: None,
        },
    )?;
    validate_projection_events("", records, records)
}

/// Projection state reused only while the selected source prefix extends within
/// one validation call. A different branch path rebuilds from its own sources.
#[derive(Default)]
struct HistoryProjectionValidationCache {
    processed_sequences: Vec<u64>,
    state: HistoryProjectionState,
    #[cfg(test)]
    total_applied_records: usize,
}

impl HistoryProjectionValidationCache {
    fn snapshot(
        &mut self,
        records: &[TranscriptRecord],
    ) -> (
        crate::event_store::HistoryArchive,
        Vec<HistoryProjectionEntry>,
    ) {
        let is_extension = self.processed_sequences.len() <= records.len()
            && self
                .processed_sequences
                .iter()
                .zip(records)
                .all(|(sequence, current)| *sequence == current.sequence);
        if !is_extension {
            self.processed_sequences.clear();
            self.state = HistoryProjectionState::default();
            #[cfg(test)]
            {
                self.total_applied_records = 0;
            }
        }
        for record in &records[self.processed_sequences.len()..] {
            self.state.apply_record(record);
            #[cfg(test)]
            {
                self.total_applied_records += 1;
            }
            self.processed_sequences.push(record.sequence);
        }
        self.state.snapshot()
    }
}

/// Validate replacement events in transcript order. A later replacement may
/// depend on an earlier one, but must never make an earlier malformed event
/// appear valid.
pub(super) fn validate_projection_events(
    session_id: &str,
    all_records: &[TranscriptRecord],
    visible: &[TranscriptRecord],
) -> anyhow::Result<()> {
    let mut history_cache = HistoryProjectionValidationCache::default();
    for record in visible {
        match &record.event {
            TranscriptEvent::ContextCompaction(event) => {
                // A compaction is validated against the branch it was committed
                // on. Root compactions carry `context_branch_id: None` even when
                // a later restore selects another branch, so they re-validate
                // against the root scope rather than the selected branch.
                let scope = context_compaction_validation_scope(
                    all_records,
                    record.sequence.saturating_sub(1),
                    SessionContextCursor {
                        branch_id: record
                            .context_branch_id
                            .clone()
                            .or_else(|| Some(ROOT_CONTEXT_BRANCH_ID.to_string())),
                        leaf_sequence: None,
                    },
                )?;
                validate_context_compaction_event_in_scope(&scope, event)?;
            }
            TranscriptEvent::HistoryPublished(_) | TranscriptEvent::HistoryApplied(_) => {
                let scope = context_compaction_validation_scope(
                    all_records,
                    record.sequence.saturating_sub(1),
                    SessionContextCursor {
                        branch_id: Some(
                            record
                                .context_branch_id
                                .clone()
                                .unwrap_or_else(|| ROOT_CONTEXT_BRANCH_ID.into()),
                        ),
                        leaf_sequence: None,
                    },
                )?;
                let (mut archive, history) =
                    history_cache.snapshot(scope.selected_history_records());
                validate_history_event_projection(&mut archive, &history, &record.event)?;
            }
            TranscriptEvent::LogicalCheckpoint(event) => {
                validate_logical_checkpoint_record(session_id, all_records, record, event)?;
            }
            _ => {}
        }
    }
    Ok(())
}
pub(crate) fn validate_context_compaction_event_in_scope(
    scope: &ContextCompactionValidationScope<'_>,
    event: &crate::event_store::ContextCompactionEvent,
) -> anyhow::Result<()> {
    ensure!(
        !event.summary.trim().is_empty(),
        "context compaction summary must not be empty"
    );

    // Legacy records have an index boundary or checkpoint and replay as
    // recorded. A record with neither is modern, including full compactions
    // whose `first_kept_entry_id` is `None`.
    let is_legacy = event.tail_start_index.is_some() || event.checkpoint.is_some();
    if !is_legacy && let Some(first_kept_entry_id) = event.first_kept_entry_id.as_deref() {
        ensure!(
            !first_kept_entry_id.trim().is_empty(),
            "modern context compaction first_kept_entry_id must not be empty"
        );
        let history = restore_history_projection(scope.selected_history_records());
        ensure!(
            history
                .iter()
                .any(|entry| entry.stable_key == first_kept_entry_id),
            "context compaction first_kept_entry_id '{}' is absent from the pre-compaction projection",
            first_kept_entry_id
        );
    }

    Ok(())
}

/// Validate source coverage against the selected branch BEFORE appending the event.
pub(crate) fn validate_history_event_in_scope(
    scope: &ContextCompactionValidationScope<'_>,
    event: &TranscriptEvent,
) -> anyhow::Result<()> {
    let records = scope.selected_history_records();
    let mut archive = crate::event_store::HistoryArchive::from_records(records)?;
    let history = restore_history_projection(records);
    validate_history_event_projection(&mut archive, &history, event)
}

fn validate_history_event_projection(
    archive: &mut crate::event_store::HistoryArchive,
    history: &[HistoryProjectionEntry],
    event: &TranscriptEvent,
) -> anyhow::Result<()> {
    match event {
        TranscriptEvent::HistoryPublished(publication) => {
            let published: std::collections::BTreeSet<_> = archive
                .publications
                .values()
                .flat_map(|p| p.source_ids.iter())
                .collect();
            let candidates: Vec<_> = history
                .iter()
                .filter(|e| {
                    !matches!(e.item, HistoryItem::ContextSummary { .. })
                        && !published.contains(&e.stable_key)
                })
                .collect();
            ensure!(
                publication.source_ids.len() <= candidates.len(),
                "history publication exceeds source frontier"
            );
            let head = &candidates[..publication.source_ids.len()];
            ensure!(
                head.iter()
                    .map(|e| &e.stable_key)
                    .eq(publication.source_ids.iter()),
                "history publication does not cover the next visible raw prefix"
            );
            crate::projection::protocol_frames::validate_history_items_complete(
                &head.iter().map(|e| e.item.clone()).collect::<Vec<_>>(),
                None,
            )?;
            archive.publish(publication.clone())?;
        }
        TranscriptEvent::HistoryApplied(application) => {
            let expected_legacy = match &archive.application {
                Some(previous) => previous.legacy_summary.clone(),
                None => {
                    let text = history
                        .iter()
                        .filter_map(|e| match &e.item {
                            HistoryItem::ContextSummary { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    (!text.is_empty()).then_some(text)
                }
            };
            ensure!(
                application.legacy_summary == expected_legacy,
                "history application must preserve its legacy baseline"
            );
            let end = match &application.first_kept_entry_id {
                Some(id) => history
                    .iter()
                    .position(|e| &e.stable_key == id)
                    .ok_or_else(|| anyhow::anyhow!("history retained boundary is absent"))?,
                None => history.len(),
            };
            let retired: Vec<_> = history[..end]
                .iter()
                .filter(|e| !matches!(e.item, HistoryItem::ContextSummary { .. }))
                .map(|e| &e.stable_key)
                .collect();
            let mut covered = Vec::new();
            for id in &application.publication_ids {
                let p = archive
                    .publications
                    .get(id)
                    .ok_or_else(|| anyhow::anyhow!("unpublished history application"))?;
                covered.extend(p.source_ids.iter());
            }
            ensure!(
                retired == covered,
                "history application retires raw sources not covered by its publications"
            );
            let tail: Vec<_> = history[end..].iter().map(|e| e.item.clone()).collect();
            crate::projection::protocol_frames::validate_history_items_complete(&tail, None)?;
            archive.apply(application.clone())?;
        }
        _ => anyhow::bail!("not a history publication or application"),
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn sanitize_compaction_summary_body(summary: &str) -> anyhow::Result<String> {
    let trimmed = summary.trim();
    ensure!(
        !trimmed.is_empty(),
        "context compaction summary must not be empty"
    );
    Ok(trimmed.to_string())
}

#[cfg(test)]
#[path = "../../tests/internal/projection/validation/validation_tests.rs"]
mod tests;
