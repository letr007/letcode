use std::sync::Arc;

use crate::agent::AutoReviewOutcome;
#[cfg(test)]
use crate::agent::{Agent, AgentTemplate, AutoReviewResolution, AutoReviewService};
#[cfg(test)]
use crate::event_store::{TranscriptEvent, read_records_allow_partial_tail};
use crate::permission::{PermissionRequest, ResolutionSink};
#[cfg(test)]
use crate::session::TranscriptRecorder;
use crate::session::event::PermissionResolutionEvent;
use crate::session::runner::{
    SessionTransportEvent, SessionTransportEventSender, subagent_event_sender,
};
use crate::subagent::events::SubagentEventSender;
#[cfg(test)]
use crate::subagent::{SubagentPool, SubagentRunGovernance, SubagentStatus};
#[cfg(test)]
use crate::tool::NormalizedSubagentInput;
#[cfg(test)]
use crate::user_content::UserMessageContent;
#[cfg(test)]
use std::sync::Mutex;

pub(crate) use crate::permission::StickyAutoReviewer;
#[cfg(test)]
pub(crate) use crate::permission::{
    expert_review_prompt, parse_reviewer_output, prepare_review_prompt,
};

const REVIEWER_AGENT_NAME: &str = "reviewer";

pub(crate) fn review_transport(
    event_tx: Option<SessionTransportEventSender>,
) -> (Option<SubagentEventSender>, Option<ResolutionSink>) {
    let subagent_events = event_tx.clone().map(subagent_event_sender);
    let resolution_sink = event_tx.map(|tx| {
        Arc::new(
            move |request: &PermissionRequest,
                  outcome: AutoReviewOutcome,
                  rationale: &str,
                  risk: Option<&str>,
                  child: Option<&str>| {
                emit_auto_resolution(Some(&tx), request, outcome, rationale, risk, child);
            },
        ) as ResolutionSink
    });
    (subagent_events, resolution_sink)
}

/// Announces a decided outcome to the session transport.
pub(crate) fn emit_auto_resolution(
    event_tx: Option<&SessionTransportEventSender>,
    request: &PermissionRequest,
    outcome: AutoReviewOutcome,
    rationale: &str,
    risk: Option<&str>,
    reviewer_child_session_id: Option<&str>,
) {
    let Some(event_tx) = event_tx else {
        return;
    };
    let call_id = request
        .call_id
        .clone()
        .unwrap_or_else(|| request.tool.clone());
    let decision = match outcome {
        AutoReviewOutcome::Deny => crate::session::PermissionDecision::Denied,
        _ => crate::session::PermissionDecision::Approved,
    };
    let _ = event_tx.send(SessionTransportEvent::PermissionResolved(
        PermissionResolutionEvent {
            call_id,
            decision,
            reason: Some(rationale.to_string()),
            tool_name: Some(request.tool.clone()),
            summary: Some(request.summary.clone()),
            origin_label: Some(REVIEWER_AGENT_NAME.into()),
            approval: Some(outcome.label().into()),
            risk: risk.map(str::to_string),
            reviewer_child_session_id: reviewer_child_session_id.map(str::to_string),
        },
    ));
}

#[cfg(test)]
#[path = "../../tests/internal/session/auto_review/tests.rs"]
mod tests;
