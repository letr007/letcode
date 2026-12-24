use anyhow::{Result, ensure};

use super::navigation::Fork;
use crate::agent::AgentEvent;
use crate::event_store::{TranscriptEvent, TurnStartedEvent};
use crate::session::TranscriptRecorder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextProjection {
    None,
    Advance,
    ReplaceScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalEffect {
    pub persisted: bool,
    pub context_projection: ContextProjection,
    pub compaction_terminal: bool,
}

impl JournalEffect {
    const IGNORED: Self = Self {
        persisted: false,
        context_projection: ContextProjection::None,
        compaction_terminal: false,
    };

    const fn persisted(context_projection: ContextProjection) -> Self {
        Self {
            persisted: true,
            context_projection,
            compaction_terminal: false,
        }
    }
}

pub(crate) fn persist_turn_start(
    recorder: &mut TranscriptRecorder,
    trigger: TranscriptEvent,
    start: TurnStartedEvent,
) -> Result<u64> {
    let start = TranscriptEvent::TurnStarted(start);
    let sequence = if let Some(fork) = Fork::at_cursor(recorder)? {
        fork.commit(recorder, [trigger, start])?
    } else {
        let branch = recorder.current_context_branch_id().map(str::to_owned);
        recorder.append_transaction(vec![(trigger, branch.clone()), (start, branch)])?[0].sequence
    };
    recorder.clear_reasoning_observations();
    Ok(sequence)
}

pub(crate) fn record_history_event(
    recorder: &mut TranscriptRecorder,
    event: TranscriptEvent,
    expected_revision: u64,
) -> Result<()> {
    let cursor = crate::projection::SessionContextCursor {
        branch_id: recorder.current_context_branch_id().map(str::to_owned),
        leaf_sequence: None,
    };
    let scope = crate::projection::context_compaction_validation_scope(
        recorder.records(),
        recorder.sequence(),
        cursor,
    )?;
    ensure!(
        scope.checkout_revision() == expected_revision,
        "historian checkout changed before publication"
    );
    crate::projection::validate_history_event_in_scope(&scope, &event)?;
    if let Some(fork) = Fork::at_cursor(recorder)? {
        fork.commit(recorder, [event])?;
        Ok(())
    } else {
        recorder.append(event)
    }
}

pub fn persist_agent_event(
    recorder: &mut TranscriptRecorder,
    event: &AgentEvent,
) -> Result<JournalEffect> {
    let effect = match event {
        AgentEvent::LlmRequestTelemetry(telemetry) => {
            recorder.record_llm_request_telemetry(telemetry.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ReasoningDone { item_id, text } => {
            recorder.record_reasoning_message(item_id, text.clone())?;
            JournalEffect::persisted(ContextProjection::Advance)
        }
        AgentEvent::AssistantMessage { parts, .. } => {
            recorder.record_assistant_parts(parts.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::AssistantToolCallBatch { parts, .. } => {
            recorder.record_assistant_parts(parts.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::InternalContinuation { text, source } => {
            recorder.record_internal_continuation(text.clone(), *source)?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ToolCallStarted {
            call_id,
            name,
            args,
        } => {
            recorder.record_tool_call_started(call_id.clone(), name.clone(), args.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ToolCallCancelled { call_id, name } => {
            recorder.record_tool_call_cancelled(call_id.clone(), name.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ToolCallFinished {
            call_id,
            name,
            ok,
            output,
        } => {
            recorder.record_tool_call_finished(
                call_id.clone(),
                name.clone(),
                *ok,
                output.clone(),
            )?;
            JournalEffect::persisted(ContextProjection::Advance)
        }
        AgentEvent::TodoSnapshotUpdated { items } => {
            recorder.record_todo_snapshot(items.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::AutoContinueChanged { state } => {
            recorder.record_auto_continue_changed(state.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::TurnContinuationBoundary => JournalEffect::IGNORED,
        AgentEvent::AutoContinuationScheduled {
            continuation_count,
            remaining_unfinished,
        } => {
            recorder
                .record_auto_continuation_scheduled(*continuation_count, *remaining_unfinished)?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ValidationAdvisory(advisory) => {
            recorder.record_validation_advisory(advisory.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ToolExecutionSummary(event) => {
            recorder.record_tool_execution_summary(event.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::HistoryPublished {
            publication,
            revision,
        } => {
            record_history_event(
                recorder,
                crate::event_store::TranscriptEvent::HistoryPublished(publication.clone()),
                *revision,
            )?;
            JournalEffect::persisted(ContextProjection::Advance)
        }
        AgentEvent::HistoryApplied {
            application,
            revision,
            blocking,
        } => {
            record_history_event(
                recorder,
                crate::event_store::TranscriptEvent::HistoryApplied(application.clone()),
                *revision,
            )?;
            JournalEffect {
                persisted: true,
                context_projection: ContextProjection::Advance,
                compaction_terminal: *blocking,
            }
        }
        AgentEvent::ContextCompacted(event) => {
            recorder.record_context_compaction(event.clone())?;
            JournalEffect {
                persisted: true,
                context_projection: ContextProjection::Advance,
                compaction_terminal: true,
            }
        }
        AgentEvent::TurnFinalized(event) => {
            recorder.clear_reasoning_observations();
            recorder.record_turn_finalized(event.clone())?;
            JournalEffect::persisted(ContextProjection::None)
        }
        AgentEvent::ReasoningDelta { item_id, .. } => {
            recorder.observe_reasoning_delta(item_id);
            JournalEffect::IGNORED
        }
        AgentEvent::ContextCompactionStarted { .. }
        | AgentEvent::ContextCompactionNoProgress(_)
        | AgentEvent::ContextCompactionFailed { .. }
        | AgentEvent::ContextCompactionDelta { .. }
        | AgentEvent::TokenUsageUpdated { .. }
        | AgentEvent::FastModeChanged { .. }
        | AgentEvent::LlmRetryScheduled(_)
        | AgentEvent::LlmRetryStarted(_)
        | AgentEvent::ModelStreamIssue { .. }
        | AgentEvent::ToolCallPending { .. }
        | AgentEvent::ToolOutputDelta { .. }
        | AgentEvent::ToolCallBatchFinished => JournalEffect::IGNORED,
    };
    Ok(effect)
}

#[cfg(test)]
#[path = "../../tests/internal/session/journal/journal_integration_tests.rs"]
mod integration_tests;
