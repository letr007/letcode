use anyhow::{Result, anyhow};
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Arc, Mutex};

use crate::agent::Agent;
use crate::permission::{PermissionApproval, PermissionRequest};
use crate::transcript::TranscriptRecorder;
use crate::user_content::UserMessageContent;

pub(crate) const REVIEW_DECISION_VOCABULARY: &str = "execute|ask_user|refuse";

pub(crate) mod jev;
pub(crate) mod sticky;
pub(crate) use sticky::StickyAutoReviewer;
#[cfg(test)]
pub(crate) use sticky::{expert_review_prompt, parse_reviewer_output};

pub(crate) type ResolutionSink = Arc<
    dyn Fn(&PermissionRequest, AutoReviewOutcome, &str, Option<&str>, Option<&str>) + Send + Sync,
>;

pub(crate) async fn prepare_review_prompt(
    agent: &mut Agent,
    prompt: String,
    transcript: &Mutex<TranscriptRecorder>,
) -> Result<String> {
    let prompt = agent
        .prepare_user_content(UserMessageContent::from(prompt))
        .await?
        .text;
    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    recorder.record_session_redaction(agent.pending_redaction_enabled())?;
    recorder.record_user_message(prompt.clone())?;
    Ok(prompt)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoReviewOutcome {
    AllowOnce,
    AllowAlways,
    Ask,
    Deny,
}

impl AutoReviewOutcome {
    pub fn approval(self) -> Option<PermissionApproval> {
        match self {
            Self::AllowOnce => Some(PermissionApproval::AllowOnce),
            Self::AllowAlways => Some(PermissionApproval::AllowAlways),
            Self::Ask => None,
            Self::Deny => Some(PermissionApproval::Deny),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AllowOnce => "once",
            Self::AllowAlways => "always",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AutoReviewResolution {
    pub outcome: AutoReviewOutcome,
    pub reason: String,
}

pub(crate) struct ParsedReview {
    pub(crate) outcome: AutoReviewOutcome,
    pub(crate) rationale: String,
    pub(crate) risk: Option<String>,
}

impl ParsedReview {
    pub(crate) fn into_resolution(self) -> AutoReviewResolution {
        AutoReviewResolution {
            outcome: self.outcome,
            reason: self.rationale,
        }
    }
}

pub(crate) fn build_review_prompt(
    request: &PermissionRequest,
    user_goal: Option<&str>,
    executor_context: Option<&str>,
) -> String {
    let args = serde_json::to_string_pretty(&request.args).unwrap_or_else(|_| "{}".into());
    let goal = user_goal.unwrap_or("(not provided)");
    let preview = request.preview.as_deref().unwrap_or("(none)");
    let executor_context = executor_context
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| format!("Requester's most recent visible message:\n{text}\n\n"))
        .unwrap_or_default();
    format!(
        "Approve or deny this tool permission request.\n\
         \n\
         User goal:\n{goal}\n\
         \n\
         {executor_context}Tool: {}\n\
         Class: {}\n\
         Summary: {}\n\
         Preview: {preview}\n\
         can_allow_always: {}\n\
         Arguments:\n{args}\n\
         \n\
         Reply with ONLY JSON:\n\
         {{\"decision\":\"{REVIEW_DECISION_VOCABULARY}\",\"risk\":\"low|medium|high\",\"rationale\":\"...\"}}\n\
         Respect the user's goal and the agent's autonomy. Refuse only when the call clearly conflicts with the user's intent or has unacceptable risk; choose ask_user whenever the state does not settle it.",
        request.tool,
        request.class.as_str(),
        request.summary,
        request.can_allow_always,
    )
}

/// Records a decided outcome in the parent transcript.
///
/// `ask` never reaches here: it is handed back to the requester for one round of
/// explanation, and to the user when that round settles nothing.
pub(crate) fn record_auto_decision(
    parent_transcript: &Mutex<TranscriptRecorder>,
    request: &PermissionRequest,
    outcome: AutoReviewOutcome,
    rationale: &str,
    risk: Option<&str>,
    reviewer_child_session_id: Option<&str>,
) -> Result<()> {
    let mut recorder = parent_transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    recorder.record_permission_decision_full(
        request.call_id.clone(),
        request.tool.clone(),
        request.args.clone(),
        outcome
            .approval()
            .is_some_and(|approval| approval.allowed()),
        Some(rationale.to_string()),
        Some("auto".into()),
        Some(outcome.label().into()),
        risk.map(str::to_string),
        reviewer_child_session_id.map(str::to_string),
    )?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct ReviewerJson {
    decision: String,
    #[serde(default)]
    risk: Option<String>,
    #[serde(default)]
    rationale: Option<String>,
}

pub(crate) struct ReviewOutput<'a> {
    pub summary: &'a str,
    pub structured_raw: Option<&'a str>,
    pub findings: &'a [String],
    pub full_output: Option<&'a str>,
}

pub(crate) fn parse_review_output(
    output: &ReviewOutput<'_>,
    can_allow_always: bool,
) -> Result<ParsedReview> {
    let raw_candidates = [
        output.full_output,
        output.structured_raw,
        Some(output.summary),
        output.findings.first().map(String::as_str),
    ];
    for candidate in raw_candidates.into_iter().flatten() {
        if let Some(parsed) = try_parse_reviewer_json(candidate, can_allow_always) {
            return Ok(parsed);
        }
    }
    Err(anyhow!(
        "auto-review returned unparseable output: {}",
        one_line(output.summary, 160)
    ))
}

fn try_parse_reviewer_json(raw: &str, can_allow_always: bool) -> Option<ParsedReview> {
    let candidate = extract_json_object(raw)?;
    let parsed: ReviewerJson = serde_json::from_str(candidate).ok()?;
    let rationale = parsed
        .rationale
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "no rationale provided".into());
    let decision = parsed.decision.trim().to_ascii_lowercase();
    let outcome = match decision.as_str() {
        "execute" | "run" | "allow_once" | "allow" | "once" => AutoReviewOutcome::AllowOnce,
        "allow_always" | "always" if can_allow_always => AutoReviewOutcome::AllowAlways,
        "allow_always" | "always" => AutoReviewOutcome::AllowOnce,
        "ask_user" | "ask" => AutoReviewOutcome::Ask,
        "refuse" | "deny" | "reject" => AutoReviewOutcome::Deny,
        _ => return None,
    };
    Some(ParsedReview {
        outcome,
        rationale,
        risk: parsed.risk,
    })
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{')
        && let Ok(Value::Object(_)) = serde_json::from_str::<Value>(trimmed)
    {
        return Some(trimmed);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    let slice = &trimmed[start..=end];
    matches!(serde_json::from_str::<Value>(slice), Ok(Value::Object(_))).then_some(slice)
}

pub(crate) fn one_line(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let mut out = flat
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    out.push('…');
    out
}
