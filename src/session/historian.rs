mod runtime;

use crate::session::TranscriptRecorder;
use crate::session::child_view::ChildLiveText;
use crate::session::runner::{
    SessionTransportEvent, SessionTransportEventSender, subagent_event_sender,
};
use crate::session::subagent::{SubagentPool, SubagentRunSummary};
use crate::session::{AssistantDeltaEvent, SessionEvent, TurnOutcome};
use anyhow::Result;
use runtime::{HistorianOutput, HistorianOutputSink, HistorianRuntime};
use std::sync::{Arc, Mutex};

pub(crate) fn historian_runtime(
    pool: SubagentPool,
    sessions_dir: std::path::PathBuf,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    event_tx: SessionTransportEventSender,
    live_text: ChildLiveText,
) -> HistorianRuntime {
    let output_tx = event_tx.clone();
    let output_live_text = live_text.clone();
    let output: HistorianOutputSink = Arc::new(move |message: HistorianOutput| match message {
        HistorianOutput::Fallback(message) => {
            let _ = output_tx.send(SessionTransportEvent::Notice(
                crate::session::NoticeEvent::info(message),
            ));
        }
        HistorianOutput::Status {
            session_id,
            running,
            failed,
        } => {
            let _ = output_tx.send(SessionTransportEvent::HistorianStatus {
                session_id,
                running,
                failed,
            });
        }
        HistorianOutput::Delta {
            child_session_id,
            text,
        } => {
            output_live_text.append(&child_session_id, &text);
            send_child_event(
                &output_tx,
                child_session_id,
                SessionEvent::AssistantDelta(AssistantDeltaEvent::new(&text)),
            );
        }
        HistorianOutput::Clear { child_session_id } => {
            output_live_text.clear(&child_session_id);
        }
        HistorianOutput::Report {
            child_session_id,
            report_json,
            ..
        } => {
            send_child_event(
                &output_tx,
                child_session_id.clone(),
                SessionEvent::AssistantDone { message_id: None },
            );
            send_child_event(
                &output_tx,
                child_session_id,
                SessionEvent::AssistantDelta(AssistantDeltaEvent::new(report_json)),
            );
        }
        HistorianOutput::Finished {
            child_session_id,
            failed,
        } => {
            send_child_event(
                &output_tx,
                child_session_id.clone(),
                SessionEvent::AssistantDone { message_id: None },
            );
            if failed {
                send_child_event(
                    &output_tx,
                    child_session_id.clone(),
                    SessionEvent::TurnFinished {
                        outcome: TurnOutcome::Failed,
                    },
                );
            }
            send_child_event(&output_tx, child_session_id, SessionEvent::Done);
        }
        HistorianOutput::Dropped { summary } => {
            emit_historian_terminal_on_drop(&output_tx, &Ok(summary));
        }
    });
    HistorianRuntime::new(
        pool,
        sessions_dir,
        transcript,
        subagent_event_sender(event_tx),
        output,
    )
}

pub(crate) fn child_output(events: SessionTransportEventSender) -> HistorianOutputSink {
    Arc::new(move |output| {
        let event = match output {
            HistorianOutput::Delta { text, .. } => {
                SessionTransportEvent::AssistantDelta(AssistantDeltaEvent::new(text))
            }
            HistorianOutput::Clear { .. } => {
                SessionTransportEvent::AssistantDone { message_id: None }
            }
            HistorianOutput::Report { sequence, .. } => SessionTransportEvent::AssistantPersisted {
                sequence,
                last_message: None,
            },
            HistorianOutput::Finished { .. } => SessionTransportEvent::Done,
            HistorianOutput::Status { .. }
            | HistorianOutput::Fallback(_)
            | HistorianOutput::Dropped { .. } => unreachable!(),
        };
        let _ = events.send(event);
    })
}

fn send_child_event(
    event_tx: &SessionTransportEventSender,
    child_session_id: String,
    event: SessionEvent,
) {
    let _ = event_tx.send(SessionTransportEvent::ChildSessionEvent {
        child_session_id,
        agent_name: Some("historian".to_string()),
        parent_tool_call_id: None,
        event,
    });
}

/// Emits the terminal the historian executor could not publish when it was dropped.
fn emit_historian_terminal_on_drop(
    event_tx: &SessionTransportEventSender,
    result: &Result<SubagentRunSummary>,
) {
    if let Ok(summary) = result {
        crate::session::tasks::delivery::emit_dropped_child_terminal(event_tx, summary);
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/historian/historian_tests.rs"]
mod tests;
