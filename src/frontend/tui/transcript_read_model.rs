//! Rebuild a `Timeline` model from persisted transcript records.
//!
//! The read side of the transcript pipeline: `TranscriptRecord`s written to disk
//! become a renderable `Timeline`. Backend-agnostic and independent of the
//! terminal rendering layers (`transcript_render` / `transcript_ratatui` /
//! `components::transcript`).

use super::timeline::{
    DelegationView, MessageRole, PermissionPromptStatus, Timeline, restored_tool_summary,
};
use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::projection::timing::TurnHistory;
use crate::projection::user_content::UserMessageSubmission;
use crate::session::{
    ErrorEvent, TodoSnapshotEvent, ToolFinishedEvent, ToolOutcome, ToolStartedEvent,
    UserMessageEvent,
};
use crate::tool::format::format_tool_call;

pub(crate) fn timeline_from_transcript_records(records: &[TranscriptRecord]) -> Timeline {
    let restore = records.first().and_then(|record| {
        crate::session::redact::installed().and_then(|redactor| {
            crate::session::redact::session_restore_map(&redactor, Some(&record.session_id))
        })
    });
    let mut projection = TranscriptTimelineProjection::default();
    for record in records {
        match &restore {
            Some(values) => {
                let mut restored = record.clone();
                restore_event(values, &mut restored.event);
                projection.apply_record(&restored);
            }
            None => projection.apply_record(record),
        }
    }
    projection.timeline.finish_bulk_restore();
    projection.timeline
}

#[derive(Default)]
struct TranscriptTimelineProjection {
    timeline: Timeline,
    turns: TurnHistory,
    /// The child's delegation prompt is recorded as a user message; the delegation block replaces it.
    pending_delegation_prompt: bool,
}

fn restore_event(values: &crate::session::redact::RestoreMap, event: &mut TranscriptEvent) {
    use crate::session::redact::restore_text;
    match event {
        TranscriptEvent::UserMessage { content } => {
            let mut parts = content.parts();
            for part in &mut parts {
                if let crate::projection::user_content::UserMessagePart::Text { text } = part {
                    *text = restore_text(values, text);
                }
            }
            content.replace_parts(parts);
        }
        TranscriptEvent::AssistantMessage { content } => {
            *content = restore_text(values, content);
        }
        TranscriptEvent::ReasoningMessage { content, .. } => {
            *content = restore_text(values, content);
        }
        TranscriptEvent::ContextCompaction(event) => {
            event.summary = restore_text(values, &event.summary);
        }
        TranscriptEvent::UserShellStarted { command, .. } => {
            *command = restore_text(values, command);
        }
        TranscriptEvent::UserShellFinished {
            command, result, ..
        } => {
            *command = restore_text(values, command);
            match result {
                Ok(result) => {
                    result.stdout.text = restore_text(values, &result.stdout.text);
                    result.stderr.text = restore_text(values, &result.stderr.text);
                }
                Err(error) => *error = restore_text(values, error),
            }
        }
        TranscriptEvent::ToolCallStarted { args, .. } => {
            crate::session::redact::restore_value(values, args);
        }
        TranscriptEvent::ToolCallFinished { output, .. } => {
            if let Some(data) = output.data.as_mut() {
                crate::session::redact::restore_value(values, data);
            }
            if let Some(error) = output.error.as_mut() {
                error.message = restore_text(values, &error.message);
            }
        }
        TranscriptEvent::AssistantTurn(turn) => {
            for part in &mut turn.parts {
                match part {
                    crate::projection::protocol_frames::AssistantPart::MessageBoundary {
                        ..
                    } => {}
                    crate::projection::protocol_frames::AssistantPart::Text { text } => {
                        *text = restore_text(values, text);
                    }
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        text, ..
                    } => {
                        *text = restore_text(values, text);
                    }
                    crate::projection::protocol_frames::AssistantPart::ToolCall(call) => {
                        call.arguments_json = restore_text(values, &call.arguments_json);
                    }
                    crate::projection::protocol_frames::AssistantPart::HostedTool(call) => {
                        crate::session::redact::restore_value(values, &mut call.arguments);
                    }
                }
            }
        }
        _ => {}
    }
}

impl TranscriptTimelineProjection {
    fn apply_record(&mut self, record: &TranscriptRecord) {
        let timing = self.turns.apply(record);
        let tool_timestamp = match &record.event {
            TranscriptEvent::ToolCallStarted { .. }
            | TranscriptEvent::ToolCallFinished { .. }
            | TranscriptEvent::ToolCallCancelled { .. } => record.timestamp_ms,
            TranscriptEvent::SubagentResult { status, .. } if status != "interrupted" => {
                record.timestamp_ms
            }
            _ => 0,
        };
        self.timeline.restore_record_at(tool_timestamp);
        match &record.event {
            TranscriptEvent::UserMessage { content } => {
                if std::mem::take(&mut self.pending_delegation_prompt) {
                    return;
                }
                self.timeline
                    .push_user_message(UserMessageEvent::from_submission(
                        UserMessageSubmission::new(
                            format!("restored-user-message-{}", record.sequence),
                            content.clone(),
                        ),
                    ))
            }
            TranscriptEvent::SessionRedaction { .. } => {}
            TranscriptEvent::UserShellStarted { id, command } => self
                .timeline
                .push_user_shell_started(id.clone(), command.clone()),
            TranscriptEvent::UserShellFinished {
                id,
                command,
                result,
            } => {
                if !self.timeline.finish_user_shell(id, result.clone()) {
                    self.timeline
                        .push_user_shell_started(id.clone(), command.clone());
                    self.timeline.finish_user_shell(id, result.clone());
                }
            }
            TranscriptEvent::AssistantTurn(turn) => {
                for part in &turn.parts {
                    if let crate::projection::protocol_frames::AssistantPart::HostedTool(call) =
                        part
                    {
                        let output = crate::tool::ToolResult::hosted(&call.name, &call.status);
                        self.timeline.push_tool_started(ToolStartedEvent {
                            call_id: call.call_id.clone(),
                            name: call.name.clone(),
                            summary: format_tool_call(&call.name, &call.arguments),
                            arguments: Some(call.arguments.to_string()),
                        });
                        self.timeline.push_tool_finished(ToolFinishedEvent {
                            duration_ms: None,
                            call_id: call.call_id.clone(),
                            name: call.name.clone(),
                            summary: restored_tool_summary(&call.name, output.ok),
                            outcome: if output.ok {
                                ToolOutcome::Success
                            } else {
                                ToolOutcome::Failure
                            },
                            output: serde_json::to_string(&output).ok(),
                        });
                    }
                }
                if let Some(content) = turn.display_text() {
                    let has_text = !content.trim().is_empty();
                    self.timeline
                        .push_restored_message(MessageRole::Assistant, content);
                    if has_text {
                        self.timeline.assistant_persisted(
                            crate::projection::protocol_frames::assistant_result_override(
                                &turn.parts,
                            ),
                        );
                    }
                }
            }
            TranscriptEvent::AssistantMessage { content } => {
                self.timeline
                    .push_restored_message(MessageRole::Assistant, content.clone());
            }
            TranscriptEvent::ContextCompaction(event) => {
                // Durable transcript: restore the full compaction block with summary.
                self.timeline
                    .push_restored_compaction(event.summary.clone());
            }
            TranscriptEvent::ReasoningMessage { content, .. } if content.is_empty() => {}
            TranscriptEvent::ReasoningMessage {
                content,
                duration_ms,
            } => {
                self.timeline.push_restored_reasoning(
                    format!("restored-reasoning-{}", record.sequence),
                    content.clone(),
                    *duration_ms,
                );
            }
            TranscriptEvent::ContextExperimentReturned {
                branch_id,
                outcome,
                summary,
                next_action,
                had_writes,
                ..
            } => self.timeline.push_restored_message(
                MessageRole::Assistant,
                crate::projection::format_context_experiment_return(
                    branch_id,
                    outcome,
                    summary,
                    next_action.as_deref(),
                    *had_writes,
                ),
            ),
            TranscriptEvent::ToolCallStarted {
                call_id,
                name,
                args,
            } => {
                let started = ToolStartedEvent {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    summary: format_tool_call(name, args),
                    arguments: Some(args.to_string()),
                };
                if name == crate::tool::names::TOOL_AGENT_WAIT
                    && args
                        .get("run_id")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|run_id| self.timeline.begin_subagent_wait(call_id, run_id))
                {
                    return;
                }
                self.timeline.push_tool_started(started);
            }
            TranscriptEvent::ToolCallFinished {
                call_id,
                name,
                ok,
                output,
            } => {
                self.timeline.push_tool_finished(ToolFinishedEvent {
                    duration_ms: None,
                    call_id: call_id.clone(),
                    name: name.clone(),
                    summary: restored_tool_summary(name, *ok),
                    outcome: if *ok {
                        ToolOutcome::Success
                    } else {
                        ToolOutcome::Failure
                    },
                    output: serde_json::to_value(output)
                        .ok()
                        .map(|value| value.to_string()),
                });
            }
            TranscriptEvent::ToolCallCancelled { call_id, name } => {
                if name == crate::tool::names::TOOL_AGENT_WAIT
                    && self.timeline.cancel_foreground_subagent_wait(call_id)
                {
                } else {
                    self.timeline.cancel_tool(call_id, name);
                }
            }
            TranscriptEvent::TodoSnapshot { items } => {
                self.timeline
                    .push_todo_snapshot(TodoSnapshotEvent::new(items.clone()));
            }
            TranscriptEvent::PermissionDecision {
                call_id,
                tool,
                args,
                allowed,
                reason,
                reviewer,
                approval,
                risk,
                reviewer_child_session_id,
            } => {
                let restored_reason = reason.clone();
                let auto_review = matches!(reviewer.as_deref(), Some("auto"));
                let origin_label = auto_review.then(|| "reviewer".to_string());
                let reviewer_child_session_id = reviewer_child_session_id.clone();
                let call_id = call_id.clone().unwrap_or_else(|| {
                    if auto_review {
                        format!("restored-auto-review-{}", record.sequence)
                    } else {
                        tool.clone()
                    }
                });
                self.timeline.push_restored_permission_decision(
                    call_id,
                    tool.clone(),
                    format_tool_call(tool, args),
                    Some(args.to_string()),
                    if *allowed {
                        PermissionPromptStatus::Approved
                    } else {
                        PermissionPromptStatus::Denied
                    },
                    restored_reason,
                    origin_label,
                    approval.clone(),
                    risk.clone(),
                    reviewer_child_session_id,
                );
            }
            TranscriptEvent::Error {
                message,
                model_failure,
            } => {
                let mut event = ErrorEvent::new(message.clone());
                event.model_failure = *model_failure;
                self.timeline.push_error(event);
            }
            TranscriptEvent::TurnStarted(_) => self.timeline.start_or_resume_turn(),
            TranscriptEvent::TurnInterrupted { .. } => {
                self.timeline.finish_turn(false, timing);
                self.timeline.cancel_foreground_subagent_waits();
                self.timeline.cancel_active_tools();
            }
            TranscriptEvent::TurnFinalized(event) => {
                self.timeline
                    .finish_turn(event.outcome == "completed", timing);
                if event.outcome == "interrupted" {
                    self.timeline.cancel_foreground_subagent_waits();
                    self.timeline.cancel_active_tools();
                }
            }
            TranscriptEvent::SubagentStarted {
                run_id,
                child_session_id,
                agent_name,
                summary,
                ..
            } => {
                self.timeline.register_subagent_started(
                    run_id,
                    child_session_id,
                    agent_name,
                    summary,
                );
            }
            TranscriptEvent::SubagentDelegation { input, .. } => {
                self.pending_delegation_prompt = true;
                self.timeline.push_restored_delegation(DelegationView {
                    objective: input.objective.clone(),
                    owned_paths: input.owned_paths.clone(),
                    model: input.model.clone(),
                    target_child_session_id: input.target_child_session_id.clone(),
                });
            }
            TranscriptEvent::SubagentResult { run_id, .. } => {
                self.timeline.settle_subagent_run(run_id);
            }
            TranscriptEvent::ToolExecutionSummary(event) => {
                if let Some(duration) = event.duration_ms {
                    self.timeline
                        .restore_tool_duration(&event.call_id, duration);
                }
            }
            TranscriptEvent::SubagentActivated { .. }
            | TranscriptEvent::SubagentLifecycle { .. }
            | TranscriptEvent::BackgroundShellStarted { .. }
            | TranscriptEvent::BackgroundShellFinished { .. }
            | TranscriptEvent::LlmRequestTelemetry { .. }
            | TranscriptEvent::SessionStarted { .. }
            | TranscriptEvent::SessionWorkspace { .. }
            | TranscriptEvent::SessionSubagentsPolicy { .. }
            | TranscriptEvent::SessionTitle { .. }
            | TranscriptEvent::ContextBranchCreated { .. }
            | TranscriptEvent::ContextBranchSummary { .. }
            | TranscriptEvent::ContextCheckout { .. }
            | TranscriptEvent::HistoryNavigation { .. }
            | TranscriptEvent::ContextExperimentStarted { .. }
            | TranscriptEvent::ContextNodeCreated { .. }
            | TranscriptEvent::ContextNodeLifecycle { .. }
            | TranscriptEvent::ContextViewOperationMetadata { .. }
            | TranscriptEvent::HistoryPublished(_)
            | TranscriptEvent::HistoryApplied(_)
            | TranscriptEvent::ContextSummaryArtifactMetadata { .. }
            | TranscriptEvent::FoldedOutputMetadata { .. }
            | TranscriptEvent::ModelChanged { .. }
            | TranscriptEvent::FastModeChanged { .. }
            | TranscriptEvent::ReasoningEffortChanged { .. }
            | TranscriptEvent::PermissionModeChanged { .. }
            | TranscriptEvent::FakeClientChanged { .. }
            | TranscriptEvent::AutoContinueChanged { .. }
            | TranscriptEvent::AutoContinuationScheduled { .. }
            | TranscriptEvent::AssistantToolCallBatch { .. }
            | TranscriptEvent::InternalContinuation { .. }
            | TranscriptEvent::ValidationAdvisory(_)
            | TranscriptEvent::LogicalCheckpoint(_)
            | TranscriptEvent::HistorianExchange(_)
            | TranscriptEvent::Unknown => {}
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/transcript_read_model/transcript_read_model_tests.rs"]
mod tests;
