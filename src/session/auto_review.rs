use std::sync::{Arc, Mutex};

#[cfg(test)]
use crate::agent::{Agent, AgentTemplate};
#[cfg(test)]
use crate::event_store::{TranscriptEvent, read_records_allow_partial_tail};
use crate::session::TranscriptRecorder;
use crate::session::event::PermissionResolutionEvent;
use crate::session::permission::AutoReviewOutcome;
#[cfg(test)]
use crate::session::permission::AutoReviewService;
#[cfg(test)]
use crate::session::permission::PermissionRequest;
use crate::session::permission::ResolutionSink;
#[cfg(test)]
use crate::session::subagent::{SubagentPool, SubagentStatus};

pub(crate) use crate::session::permission::StickyAutoReviewer;
#[cfg(test)]
pub(crate) use crate::session::permission::{
    expert_review_prompt, parse_reviewer_output, prepare_review_prompt,
};

const REVIEWER_AGENT_NAME: &str = "reviewer";

pub(crate) fn resolution_sink(
    transcript: Option<Arc<Mutex<TranscriptRecorder>>>,
    publish: impl Fn(PermissionResolutionEvent) -> anyhow::Result<()> + Send + Sync + 'static,
) -> ResolutionSink {
    Arc::new(move |request, resolution| {
        let outcome = resolution.outcome;
        let decision = match outcome {
            AutoReviewOutcome::Deny => crate::session::PermissionDecision::Denied,
            _ => crate::session::PermissionDecision::Approved,
        };
        if let Some(transcript) = &transcript {
            transcript
                .lock()
                .map_err(|_| anyhow::anyhow!("transcript recorder poisoned"))?
                .record_permission_decision_full(
                    request.call_id.clone(),
                    request.tool.clone(),
                    request.args.clone(),
                    outcome != AutoReviewOutcome::Deny,
                    Some(resolution.reason.clone()),
                    Some("auto".into()),
                    Some(outcome.label().into()),
                    resolution.risk.clone(),
                    resolution.reviewer_child_session_id.clone(),
                )?;
        }
        publish(PermissionResolutionEvent {
            call_id: request
                .call_id
                .clone()
                .unwrap_or_else(|| request.tool.clone()),
            decision,
            reason: Some(resolution.reason.clone()),
            tool_name: Some(request.tool.clone()),
            summary: Some(request.summary.clone()),
            origin_label: Some(REVIEWER_AGENT_NAME.into()),
            approval: Some(outcome.label().into()),
            risk: resolution.risk.clone(),
            reviewer_child_session_id: resolution.reviewer_child_session_id.clone(),
        })
    })
}

#[cfg(test)]
#[path = "../../tests/internal/session/auto_review/auto_review_tests.rs"]
mod tests;
