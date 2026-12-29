use anyhow::{Result, anyhow};
use tracing::warn;

use super::events::{
    emit_context_projection_update, retry_lifecycle_event, tool_finished_event, tool_started_event,
};
use super::{AgentRunner, SessionTransportEvent, SessionTransportEventSender};
use crate::agent::{AgentEvent, LlmRequestTelemetryPhase, ModelStreamIssueKind};
use crate::session::child_view::ChildLiveText;
use crate::session::journal::{ContextProjection, persist_agent_event};
use crate::session::{
    NoticeEvent, NoticeId, ProcessIssueEvent, ReasoningDeltaEvent, ReasoningDoneEvent,
    RuntimeContextDisposition, TodoSnapshotEvent, TokenUsageEvent, ToolCancelledEvent,
    ToolOutputDeltaEvent, ToolPendingEvent,
};

pub(super) struct Feedback<'a> {
    runner: &'a AgentRunner,
    batch: RuntimeContextDisposition,
}

impl<'a> Feedback<'a> {
    pub(super) fn new(runner: &'a AgentRunner) -> Self {
        Self {
            runner,
            batch: RuntimeContextDisposition::Advance,
        }
    }

    pub(super) fn apply(&mut self, event: AgentEvent) -> Result<()> {
        let detail = match self.commit(&event) {
            Err(error) if matches!(event, AgentEvent::ToolExecutionSummary(_)) => {
                warn!(error = %error, "failed to record agent audit event; continuing runner");
                return Ok(());
            }
            result => result?,
        };
        let runner = self.runner;
        match event {
            AgentEvent::ContextCompactionStarted { .. } => {
                runner.emit(SessionTransportEvent::CompactionStarted)?;
            }
            AgentEvent::ContextCompactionNoProgress(no_progress) => {
                runner.emit(SessionTransportEvent::CompactionNoProgress {
                    blockers: no_progress
                        .blockers
                        .into_iter()
                        .map(|blocker| blocker.label().to_string())
                        .collect(),
                })?;
            }
            AgentEvent::ContextCompactionFailed { .. } => {
                runner.emit(SessionTransportEvent::CompactionFailed)?;
            }
            AgentEvent::ContextCompactionDelta { delta } => {
                runner.emit(SessionTransportEvent::CompactionPreviewDelta { delta })?;
            }
            AgentEvent::TokenUsageUpdated {
                used_tokens,
                context_window_tokens,
                input_tokens,
                output_tokens,
                output_duration_ms,
                cached_tokens,
                cache_report,
            } => {
                runner.emit(SessionTransportEvent::TokenUsage(
                    TokenUsageEvent::with_breakdown(
                        used_tokens,
                        context_window_tokens,
                        input_tokens,
                        output_tokens,
                        cached_tokens,
                    )
                    .with_output_duration_ms(output_duration_ms)
                    .with_cache_report(cache_report),
                ))?;
            }
            AgentEvent::LlmRequestTelemetry(telemetry) => {
                if telemetry.phase == LlmRequestTelemetryPhase::Prepared {
                    runner.emit(SessionTransportEvent::PreparedTokenUsage(
                        TokenUsageEvent::with_breakdown(
                            telemetry.estimated_request_tokens,
                            telemetry.context_window_tokens,
                            telemetry.estimated_request_tokens,
                            0,
                            0,
                        )
                        .with_prepared(true)
                        .with_prompt_composition(telemetry.prompt_composition),
                    ))?;
                }
            }
            AgentEvent::FastModeChanged { enabled } => {
                if runner.child_session_id.is_none() {
                    runner.emit(SessionTransportEvent::FastModeChanged { enabled })?;
                }
                runner.emit(SessionTransportEvent::Notice(
                    NoticeEvent::info("Fast mode auto-disabled: current model is unavailable")
                        .with_message_id(NoticeId::FastModeAutoDisabled),
                ))?;
            }
            AgentEvent::LlmRetryScheduled(retry) => {
                runner.emit(SessionTransportEvent::RetryScheduled(
                    retry_lifecycle_event(retry),
                ))?;
            }
            AgentEvent::LlmRetryStarted(retry) => {
                runner.emit(SessionTransportEvent::RetryStarted(retry_lifecycle_event(
                    retry,
                )))?;
            }
            AgentEvent::ReasoningDelta { item_id, delta } => {
                runner.emit(SessionTransportEvent::ReasoningDelta(
                    ReasoningDeltaEvent::new(item_id, delta),
                ))?;
            }
            AgentEvent::ReasoningDone { .. } => runner.advance_context()?,
            AgentEvent::ModelStreamIssue {
                kind,
                message,
                detail,
                action,
            } => {
                let message_id = match kind {
                    ModelStreamIssueKind::Recovering => NoticeId::StreamRecovering,
                    ModelStreamIssueKind::LengthLimit => NoticeId::OutputLengthLimit,
                };
                runner.emit(SessionTransportEvent::ProcessIssue(ProcessIssueEvent {
                    message: [Some(message), detail, Some(action)]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" "),
                    message_id: Some(message_id),
                }))?;
            }
            AgentEvent::HostedToolDone(call) => {
                runner.emit(SessionTransportEvent::ToolStarted(tool_started_event(
                    call.call_id.clone(),
                    call.name.clone(),
                    call.arguments,
                )))?;
                let output = crate::tool::ToolResult::hosted(&call.name, &call.status);
                runner.emit(SessionTransportEvent::ToolFinished(tool_finished_event(
                    call.call_id,
                    call.name,
                    output.ok,
                    None,
                    output,
                )))?;
            }
            AgentEvent::ToolCallPending { call_id, name } => {
                runner.emit(SessionTransportEvent::ToolPending(ToolPendingEvent::new(
                    call_id, name,
                )))?;
            }
            AgentEvent::ToolOutputDelta {
                call_id,
                stream,
                chunk,
            } => {
                runner.emit(SessionTransportEvent::ToolOutputDelta(
                    ToolOutputDeltaEvent::new(call_id, stream, chunk),
                ))?;
            }
            AgentEvent::ToolCallBatchFinished => self.finish_batch()?,
            AgentEvent::TodoSnapshotUpdated { items } => {
                runner.emit(SessionTransportEvent::TodoSnapshot(TodoSnapshotEvent::new(
                    items,
                )))?;
            }
            AgentEvent::HistoryApplied { blocking, .. } => {
                let _ = runner.advance_context();
                if blocking {
                    let _ =
                        runner.emit(SessionTransportEvent::CompactionCommitted { summary: None });
                }
            }
            AgentEvent::ContextCompacted(event) => {
                let _ = runner.advance_context();
                let _ = runner.emit(SessionTransportEvent::CompactionCommitted {
                    summary: Some(event.summary),
                });
            }
            AgentEvent::AssistantMessage { .. }
            | AgentEvent::AssistantToolCallBatch { .. }
            | AgentEvent::InternalContinuation { .. }
            | AgentEvent::ToolCallStarted { .. }
            | AgentEvent::ToolCallFinished { .. }
            | AgentEvent::ToolCallCancelled { .. }
            | AgentEvent::ValidationAdvisory(_)
            | AgentEvent::ToolExecutionSummary(_)
            | AgentEvent::HistoryPublished { .. }
            | AgentEvent::TurnFinalized(_) => {}
        }
        if let Some(detail) = detail {
            runner.emit(detail)?;
        }
        Ok(())
    }

    fn commit(&mut self, event: &AgentEvent) -> Result<Option<SessionTransportEvent>> {
        let runner = self.runner;
        if let (Some(live_text), Some(id)) = (&runner.child_live_text, &runner.child_session_id) {
            clear_live_text_before_assistant_persist(live_text, id, event);
        }
        let Some(transcript) = &runner.transcript else {
            return Ok(committed_detail(None, event));
        };
        let mut recorder = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        let effect = persist_agent_event(&mut recorder, event)?;
        if effect.context_projection == ContextProjection::ReplaceScope {
            self.batch = RuntimeContextDisposition::ReplaceScope;
        }
        let publisher = runner
            .event_tx
            .as_ref()
            .filter(|sender| runner.child_session_id.is_none() || sender.is_child());
        if let Some(sender) = publisher
            && let AgentEvent::AssistantMessage { parts }
            | AgentEvent::AssistantToolCallBatch { parts } = event
        {
            let _ = sender.send(SessionTransportEvent::AssistantPersisted {
                sequence: recorder.sequence(),
                last_message: crate::projection::protocol_frames::assistant_result_override(parts)
                    .map(|text| {
                        crate::session::redact::restore_session_text(recorder.session_id(), &text)
                    }),
            });
        }
        let mut detail = committed_detail(Some(recorder.session_id()), event);
        if runner.child_session_id.is_some()
            && let Some(child) = publisher
            && let Some(event) = detail.take()
        {
            let _ = child.send(event);
        }
        Ok(detail)
    }

    fn finish_batch(&mut self) -> Result<()> {
        let runner = self.runner;
        let disposition = std::mem::replace(&mut self.batch, RuntimeContextDisposition::Advance);
        emit_context_projection_update(
            &runner.event_tx,
            &runner.transcript,
            runner.child_session_id.as_deref(),
            runner.permission_origin.as_deref(),
            runner.parent_tool_call_id.as_deref(),
            disposition,
        )?;
        if runner.child_session_id.is_none()
            || runner
                .event_tx
                .as_ref()
                .is_some_and(SessionTransportEventSender::is_child)
        {
            runner.emit(SessionTransportEvent::ToolBatchFinished)?;
        }
        Ok(())
    }
}

pub(crate) fn clear_live_text_before_assistant_persist(
    live_text: &ChildLiveText,
    child_session_id: &str,
    event: &AgentEvent,
) {
    if matches!(
        event,
        AgentEvent::AssistantMessage { .. } | AgentEvent::AssistantToolCallBatch { .. }
    ) {
        live_text.clear(child_session_id);
    }
}

fn committed_detail(session_id: Option<&str>, event: &AgentEvent) -> Option<SessionTransportEvent> {
    let values = || {
        let id = session_id?;
        let redactor = crate::session::redact::installed()?;
        crate::session::redact::session_restore_map(&redactor, Some(id))
    };
    Some(match event {
        AgentEvent::ReasoningDone { item_id, text } => {
            let text = values().map_or_else(
                || text.clone(),
                |values| crate::session::redact::restore_text(&values, text),
            );
            SessionTransportEvent::ReasoningDone(ReasoningDoneEvent::new(item_id, text))
        }
        AgentEvent::ToolCallStarted {
            call_id,
            name,
            args,
        } => {
            let mut args = args.clone();
            if let Some(values) = values() {
                crate::session::redact::restore_value(&values, &mut args);
            }
            SessionTransportEvent::ToolStarted(tool_started_event(
                call_id.clone(),
                name.clone(),
                args,
            ))
        }
        AgentEvent::ToolCallFinished {
            call_id,
            name,
            ok,
            duration_ms,
            output,
        } => {
            let mut output = output.clone();
            if let Some(values) = values() {
                if let Some(data) = output.data.as_mut() {
                    crate::session::redact::restore_value(&values, data);
                }
                if let Some(error) = output.error.as_mut() {
                    error.message = crate::session::redact::restore_text(&values, &error.message);
                }
            }
            SessionTransportEvent::ToolFinished(tool_finished_event(
                call_id.clone(),
                name.clone(),
                *ok,
                *duration_ms,
                output,
            ))
        }
        AgentEvent::ToolCallCancelled { call_id, name } => {
            SessionTransportEvent::ToolCancelled(ToolCancelledEvent::new(call_id, name))
        }
        _ => return None,
    })
}
