use super::usage::TokenUsage;
use crate::event_store::{TranscriptEvent, TranscriptRecord};
use std::time::Instant;

#[derive(Default)]
pub(crate) struct SessionMetrics {
    turn: Option<Turn>,
}

struct Turn {
    id: u64,
    start: Instant,
    usage: TokenUsage,
    calls: u64,
    failures: u64,
    cancelled: u64,
}

impl SessionMetrics {
    pub(crate) fn attempt_duration(record: &TranscriptRecord, duration_ms: u64) {
        if let TranscriptEvent::LlmRequestTelemetry {
            turn_id,
            iteration,
            attempt,
            phase,
            provider_input_tokens,
            provider_output_tokens,
            provider_cached_tokens,
            ..
        } = &record.event
        {
            tracing::debug!(
                session_id = %record.session_id,
                sequence = record.sequence,
                turn_id,
                iteration,
                attempt,
                phase,
                duration_ms,
                input_tokens = provider_input_tokens,
                output_tokens = provider_output_tokens,
                cached_tokens = provider_cached_tokens,
                "model attempt"
            );
        }
    }

    pub(crate) fn observe(&mut self, record: &TranscriptRecord) {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        use TranscriptEvent as Event;
        match &record.event {
            Event::TurnStarted(start) => {
                self.turn = Some(Turn {
                    id: start.turn_id,
                    start: Instant::now(),
                    usage: TokenUsage::default(),
                    calls: 0,
                    failures: 0,
                    cancelled: 0,
                })
            }
            Event::TurnFinalized(end) => self.finish(record, &end.outcome),
            Event::TurnInterrupted { .. } => self.finish(record, "interrupted"),
            Event::LlmRequestTelemetry { .. } => {
                if let Some(turn) = self.turn.as_mut()
                    && let Some((_, sample)) = TokenUsage::from_attempt(&record.event)
                {
                    turn.usage.add(&sample);
                }
            }
            Event::ToolCallFinished { ok, .. } => {
                if let Some(turn) = self.turn.as_mut() {
                    turn.calls += 1;
                    turn.failures += u64::from(!ok);
                }
            }
            Event::ToolCallCancelled { .. } => {
                if let Some(turn) = self.turn.as_mut() {
                    turn.cancelled += 1;
                }
            }
            Event::SubagentStarted {
                run_id,
                child_session_id,
                ..
            } => trace_task(
                record,
                "subagent",
                run_id,
                Some(child_session_id),
                "started",
            ),
            Event::SubagentResult {
                run_id,
                child_session_id,
                status,
                ..
            } => trace_task(record, "subagent", run_id, Some(child_session_id), status),
            Event::UserShellStarted { id, .. } => {
                trace_task(record, "user_shell", id, None, "started")
            }
            Event::UserShellFinished { id, .. } => {
                trace_task(record, "user_shell", id, None, "finished")
            }
            Event::BackgroundShellStarted { task_id, .. } => {
                trace_task(record, "background_shell", task_id, None, "started")
            }
            Event::BackgroundShellFinished { task_id, .. } => {
                trace_task(record, "background_shell", task_id, None, "finished")
            }
            _ => {}
        }
    }

    fn finish(&mut self, record: &TranscriptRecord, outcome: &str) {
        if let Some(turn) = self.turn.take() {
            tracing::debug!(
                session_id = %record.session_id,
                sequence = record.sequence,
                turn_id = turn.id,
                outcome,
                duration_ms = turn.start.elapsed().as_millis(),
                requests = turn.usage.requests,
                unreported_requests = turn.usage.unreported_requests,
                input_tokens = turn.usage.input_tokens,
                output_tokens = turn.usage.output_tokens,
                cached_input_tokens = turn.usage.cached_input_tokens,
                unknown_cache_input_tokens = turn.usage.unknown_cache_input_tokens,
                cache_write_tokens = turn.usage.cache_write_tokens,
                tool_calls = turn.calls,
                tool_failures = turn.failures,
                tool_cancellations = turn.cancelled,
                "session turn"
            );
        }
    }
}

fn trace_task(
    record: &TranscriptRecord,
    kind: &str,
    task_id: &str,
    child_session_id: Option<&str>,
    status: &str,
) {
    tracing::debug!(
        session_id = %record.session_id,
        sequence = record.sequence,
        timestamp_ms = record.timestamp_ms,
        kind,
        task_id,
        child_session_id,
        status,
        "session task"
    );
}
