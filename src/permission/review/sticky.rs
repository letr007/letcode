use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, bail};
use futures_util::FutureExt;

use crate::agent::{
    Agent, AgentTemplate, AutoReviewOutcome, AutoReviewResolution, AutoReviewService,
};
use crate::event_store::{TranscriptEvent, read_records_allow_partial_tail};
use crate::permission::{
    ParsedReview, PermissionRequest, ResolutionSink, ReviewOutput, build_review_prompt, one_line,
    parse_review_output, prepare_review_prompt, record_auto_decision,
};
use crate::session::TranscriptRecorder;
use crate::subagent::events::SubagentEventSender;
use crate::subagent::{SubagentPool, SubagentRunGovernance, SubagentStatus};
use crate::tool::NormalizedSubagentInput;

#[derive(Clone)]
pub(crate) struct StickyAutoReviewer {
    pub(crate) inner: Arc<Mutex<StickyAutoReviewerState>>,
    review_gate: Arc<tokio::sync::Mutex<()>>,
    pool: SubagentPool,
    sessions_dir: std::path::PathBuf,
    parent_transcript: Arc<Mutex<TranscriptRecorder>>,
    subagent_events: Option<SubagentEventSender>,
    resolution_sink: Option<ResolutionSink>,
    route_api_key_configured: Arc<Mutex<indexmap::IndexMap<String, bool>>>,
    provider_api_key_hints: Arc<Mutex<indexmap::IndexMap<String, String>>>,
    api_key_hint: String,
}

pub(crate) struct StickyAutoReviewerState {
    pub(crate) child_session_id: Option<String>,
}

impl StickyAutoReviewer {
    pub(crate) fn new(
        pool: SubagentPool,
        sessions_dir: std::path::PathBuf,
        parent_transcript: Arc<Mutex<TranscriptRecorder>>,
        subagent_events: Option<SubagentEventSender>,
        resolution_sink: Option<ResolutionSink>,
        route_api_key_configured: Arc<Mutex<indexmap::IndexMap<String, bool>>>,
        provider_api_key_hints: Arc<Mutex<indexmap::IndexMap<String, String>>>,
        api_key_hint: String,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(StickyAutoReviewerState {
                child_session_id: None,
            })),
            review_gate: Arc::new(tokio::sync::Mutex::new(())),
            pool,
            sessions_dir,
            parent_transcript,
            subagent_events,
            resolution_sink,
            route_api_key_configured,
            provider_api_key_hints,
            api_key_hint,
        }
    }

    pub(crate) fn resolve_route(
        &self,
        parent: &Agent,
        template: &AgentTemplate,
        takeover_child_session_id: Option<&str>,
    ) -> Result<crate::configuration::ModelRoute> {
        let recorded_route = takeover_child_session_id
            .map(|child_session_id| -> Result<_> {
                let records = read_records_allow_partial_tail(
                    crate::event_store::child_sessions_dir(&self.sessions_dir)
                        .join(format!("{child_session_id}.jsonl")),
                )?;
                let route = crate::projection::restore_latest_model(&records).ok_or_else(|| {
                    anyhow!(
                        "takeover failed: child `{child_session_id}` has no recorded model route"
                    )
                })?;
                crate::configuration::ModelRoute::parse(&route).map_err(|error| {
                    anyhow!(
                        "takeover failed: child `{child_session_id}` recorded an invalid model route: {error}"
                    )
                })
            })
            .transpose()?;
        crate::agent::AgentFactory::resolve_subagent_route(
            parent,
            template,
            recorded_route.as_ref(),
            recorded_route.is_some(),
        )
    }

    fn route_has_api_key(
        &self,
        parent: &Agent,
        route: &crate::configuration::ModelRoute,
    ) -> Result<bool> {
        self.route_api_key_configured
            .lock()
            .map_err(|_| anyhow!("route credential state poisoned"))
            .map(|configured| {
                configured
                    .get(&route.display_name())
                    .copied()
                    .unwrap_or_else(|| {
                        crate::agent::AgentFactory::resolve_subagent_route(
                            parent,
                            &AgentTemplate::reviewer(),
                            None,
                            false,
                        )
                        .is_ok_and(|current| current == *route)
                    })
            })
    }

    fn missing_api_key_rationale(&self, route: &crate::configuration::ModelRoute) -> String {
        let hint = self
            .provider_api_key_hints
            .lock()
            .ok()
            .and_then(|hints| hints.get(&route.provider).cloned())
            .unwrap_or_else(|| self.api_key_hint.clone());
        format!(
            "auto-review unavailable: API key is not set for reviewer route '{}'. {hint}",
            route.display_name()
        )
    }

    #[cfg(test)]
    pub(crate) fn sticky_child_id(&self) -> String {
        self.inner
            .lock()
            .ok()
            .and_then(|state| state.child_session_id.clone())
            .unwrap_or_default()
    }

    fn latest_user_goal(&self) -> Option<String> {
        let recorder = self.parent_transcript.lock().ok()?;
        let records = read_records_allow_partial_tail(recorder.path()).ok()?;
        records
            .into_iter()
            .rev()
            .find_map(|record| match record.event {
                TranscriptEvent::UserMessage { content, .. } => {
                    let text = content.text.trim();
                    (!text.is_empty()).then(|| text.to_string())
                }
                _ => None,
            })
    }

    fn record_decision(
        &self,
        request: &PermissionRequest,
        parsed: &ParsedReview,
        child_session_id: &str,
    ) -> Result<()> {
        record_auto_decision(
            &self.parent_transcript,
            request,
            parsed.outcome,
            &parsed.rationale,
            parsed.risk.as_deref(),
            (!child_session_id.is_empty()).then_some(child_session_id),
        )
    }
}

impl AutoReviewService for StickyAutoReviewer {
    fn review<'a>(
        &'a self,
        parent: &'a Agent,
        request: PermissionRequest,
        user_goal: Option<String>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AutoReviewResolution>> + Send + 'a>,
    > {
        Box::pin(async move {
            let _review_guard = self.review_gate.lock().await;

            let template = AgentTemplate::reviewer();
            let takeover = self
                .inner
                .lock()
                .map_err(|_| anyhow!("auto-reviewer state poisoned"))?
                .child_session_id
                .clone();
            let route = self.resolve_route(parent, &template, takeover.as_deref())?;
            if !self.route_has_api_key(parent, &route)? {
                bail!("{}", self.missing_api_key_rationale(&route));
            }

            let goal = user_goal.or_else(|| self.latest_user_goal());
            let prompt = expert_review_prompt(parent, &request, goal.as_deref());

            let parent_session_id = self
                .parent_transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?
                .session_id()
                .to_string();
            let parent_turn_id = format!(
                "auto-review-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
            );

            let event_sender = self.subagent_events.clone();
            let input = NormalizedSubagentInput {
                objective: prompt.clone(),
                owned_paths: Vec::new(),
                timeout_secs: template.timeout_secs,
                max_tool_calls: template.max_tool_calls,
                model: None,
                target_child_session_id: takeover.clone(),
                background: false,
            };
            let governance = SubagentRunGovernance {
                timeout_secs: input.effective_timeout_secs(template.timeout_secs),
                max_tool_calls: input.effective_max_tool_calls(template.max_tool_calls),
                model: None,
                input,
            };

            // Custom executor: SilentDeny permissions (no human UI) and no parent
            // tool-call projection — reviewer is not a delegated agent__* tool.
            let full_output = Arc::new(Mutex::new(None));
            let full_output_for_executor = Arc::clone(&full_output);
            let summary = match self
                .pool
                .run_with_executor(
                    parent,
                    template,
                    prompt,
                    governance,
                    self.sessions_dir.clone(),
                    parent_session_id,
                    parent_turn_id,
                    Some(Arc::clone(&self.parent_transcript)),
                    event_sender,
                    takeover,
                    move |mut agent,
                          prompt,
                          transcript,
                          _event_sender,
                          _child_session_id,
                          _agent_name| {
                        let full_output = Arc::clone(&full_output_for_executor);
                        async move {
                            let prompt =
                                prepare_review_prompt(&mut agent, prompt, &transcript).await?;
                            let output = agent
                                .run_resolved_text_oneshot(&prompt)
                                .await
                                .map_err(|error| anyhow!("auto-review failed: {error:#}"))?;
                            {
                                let mut recorder = transcript
                                    .lock()
                                    .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                                recorder.record_assistant_message(output.clone())?;
                            }
                            *full_output
                                .lock()
                                .map_err(|_| anyhow!("auto-review output capture poisoned"))? =
                                Some(output.clone());
                            Ok(output)
                        }
                        .boxed()
                    },
                )
                .await
            {
                Ok(summary) => summary,
                Err(error) => return Err(anyhow!("auto-review failed: {error:#}")),
            };

            let child_session_id = summary.child_session_id.clone();
            {
                let mut state = self
                    .inner
                    .lock()
                    .map_err(|_| anyhow!("auto-reviewer state poisoned"))?;
                state.child_session_id = Some(child_session_id.clone());
            }

            let full_output = full_output
                .lock()
                .map_err(|_| anyhow!("auto-review output capture poisoned"))?;
            if summary.status != SubagentStatus::Completed {
                bail!(
                    "auto-review did not complete: {}",
                    one_line(&summary.summary, 160)
                );
            }
            let parsed =
                parse_reviewer_output(&summary, full_output.as_deref(), request.can_allow_always)?;
            if parsed.outcome == AutoReviewOutcome::Ask {
                // Not a decision: the call goes to the user through the same prompt
                // `default` mode uses, and that path records the answer. The reviewer's
                // reasoning stays in its own child transcript.
                tracing::debug!(
                    call_id = request.call_id.as_deref().unwrap_or_default(),
                    rationale = %parsed.rationale,
                    "auto-review left the call to the user"
                );
                return Ok(parsed.into_resolution());
            }

            self.record_decision(&request, &parsed, &child_session_id)?;
            self.emit_resolution(&request, &parsed, &child_session_id);

            Ok(parsed.into_resolution())
        })
    }

    fn clear_sticky(&self) {
        if let Ok(mut state) = self.inner.lock() {
            state.child_session_id = None;
        }
    }
}

impl StickyAutoReviewer {
    fn emit_resolution(
        &self,
        request: &PermissionRequest,
        parsed: &ParsedReview,
        child_session_id: &str,
    ) {
        if let Some(sink) = &self.resolution_sink {
            sink(
                request,
                parsed.outcome,
                &parsed.rationale,
                parsed.risk.as_deref(),
                (!child_session_id.is_empty()).then_some(child_session_id),
            );
        }
    }
}

/// The reviewer expert's prompt, carrying the requesting agent's own most
/// recent visible narration next to the goal it is judged against.
pub(crate) fn expert_review_prompt(
    parent: &Agent,
    request: &PermissionRequest,
    user_goal: Option<&str>,
) -> String {
    let executor_context = parent.last_visible_assistant_text();
    build_review_prompt(request, user_goal, executor_context.as_deref())
}

pub(crate) fn parse_reviewer_output(
    summary: &crate::event_store::SubagentRunSummary,
    full_output: Option<&str>,
    can_allow_always: bool,
) -> Result<ParsedReview> {
    parse_review_output(
        &ReviewOutput {
            summary: &summary.summary,
            structured_raw: summary.structured_result.raw_excerpt.as_deref(),
            findings: &summary.structured_result.findings,
            full_output,
        },
        can_allow_always,
    )
}
