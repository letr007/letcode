use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::interaction::Interactions;
use super::scheduler::TurnUpdates;
use anyhow::{Result, anyhow};
use tracing::warn;

use crate::agent::Agent;
#[cfg(test)]
use crate::agent::SubagentDelegate;
use crate::event_store::{
    InternalContinuationSource, TranscriptEvent, TurnStartedEvent, any_record_where,
    record_is_session_title, record_is_user_message,
};
use crate::projection::user_content::{
    UserMessageContent, UserMessageSubmission, UserSkillMaterial,
};
use crate::session::TranscriptRecorder;
use crate::session::child_view::ChildLiveText;
use crate::session::journal::persist_turn_start;
use crate::session::permission::{PermissionApproval, PermissionRequest};
use crate::session::subagent::SubagentPool;
use crate::session::subagent::events::SubagentEventSender;

mod events;
mod feedback;
mod formatting;
mod subagent_delegate;

use events::SessionTransportEventMode;
pub(crate) use events::{
    ModelCatalogEntry, ModelCatalogReasoning, ModelCatalogUpdatedEvent, PermissionResponse,
    SessionResumeSource, SessionTransportEvent, SessionTransportEventSender,
};

use events::{
    emit_context_projection_updates, permission_request_event, permission_resolution_event,
    record_transcript, send_optional_event, send_scoped_event,
};
use feedback::Feedback;
#[cfg(test)]
pub(crate) use feedback::clear_live_text_before_assistant_persist;
use subagent_delegate::RunnerSubagentDelegate;

use crate::session::{AssistantDeltaEvent, ErrorEvent, NoticeEvent, UserMessageEvent};

pub(crate) struct AgentRunner {
    interactions: Interactions,
    event_tx: Option<SessionTransportEventSender>,
    session_title_event_tx: Option<SessionTransportEventSender>,
    transcript: Option<Arc<Mutex<TranscriptRecorder>>>,
    event_mode: SessionTransportEventMode,
    child_session_id: Option<String>,
    permission_origin: Option<String>,
    parent_tool_call_id: Option<String>,
    subagent_delegate: Option<Arc<RunnerSubagentDelegate>>,
    child_live_text: Option<ChildLiveText>,
}

fn observe_user_wait(
    transcript: &Option<Arc<Mutex<TranscriptRecorder>>>,
) -> Result<Option<super::interaction::Waiting>> {
    let mut waiting = None;
    record_transcript(transcript, |recorder| {
        waiting = Some(recorder.user_wait.start());
        Ok(())
    })?;
    Ok(waiting)
}

fn resolve_input_skills(
    content: &mut UserMessageContent,
    registry: Option<&crate::guidance::skills::SkillRegistry>,
) -> Result<()> {
    if content.selected_skills.is_empty() {
        return Ok(());
    }
    let mut saved = std::mem::take(&mut content.skill_material)
        .into_iter()
        .map(|entry| (entry.name.clone(), entry))
        .collect::<std::collections::HashMap<_, _>>();
    let mut seen = std::collections::HashSet::new();
    content
        .selected_skills
        .retain(|name| seen.insert(name.clone()));
    for name in &content.selected_skills {
        let material = if let Some(material) = saved.remove(name) {
            material
        } else {
            let skill = registry
                .and_then(|registry| registry.get(name))
                .ok_or_else(|| anyhow!("unknown selected skill: {name}"))?;
            UserSkillMaterial {
                name: name.clone(),
                content: Some(skill.content.clone()),
            }
        };
        content.skill_material.push(material);
    }
    Ok(())
}

pub(crate) async fn load_turn_instructions(agent: &mut Agent) -> Result<()> {
    if let Some(guidance) = agent.guidance().cloned() {
        let files = tokio::task::spawn_blocking(move || guidance.instructions()).await??;
        agent.install_instructions(&files);
    }
    Ok(())
}

impl AgentRunner {
    pub(crate) fn with_interactions(mut self, interactions: Interactions) -> Self {
        self.interactions = interactions;
        self
    }

    #[cfg(test)]
    pub fn with_subagent_runtime(
        self,
        runtime: SubagentPool,
        sessions_dir: PathBuf,
        route_api_key_configured: indexmap::IndexMap<String, bool>,
        provider_api_key_hints: indexmap::IndexMap<String, String>,
        api_key_hint: String,
        background_control_tx: Option<
            tokio::sync::mpsc::UnboundedSender<super::engine::SessionEngineControl>,
        >,
        background_event_tx: Option<SessionTransportEventSender>,
    ) -> Self {
        self.with_subagent_runtime_inner(
            runtime,
            sessions_dir,
            route_api_key_configured,
            provider_api_key_hints,
            api_key_hint,
            background_control_tx,
            background_event_tx,
            None,
            None,
        )
    }

    pub(super) fn with_subagent_runtime_inner(
        self,
        runtime: SubagentPool,
        sessions_dir: PathBuf,
        route_api_key_configured: indexmap::IndexMap<String, bool>,
        provider_api_key_hints: indexmap::IndexMap<String, String>,
        api_key_hint: String,
        background_control_tx: Option<
            tokio::sync::mpsc::UnboundedSender<super::engine::SessionEngineControl>,
        >,
        background_event_tx: Option<SessionTransportEventSender>,
        completion_events: Option<Arc<Mutex<SessionTransportEventSender>>>,
        #[cfg(test)] background_child_started_tx: Option<
            tokio::sync::mpsc::UnboundedSender<String>,
        >,
        #[cfg(not(test))] _background_child_started_tx: Option<()>,
    ) -> Self {
        let mut self_ = self;
        if let Some(transcript) = self_.transcript.clone() {
            self_.subagent_delegate = Some(Arc::new(RunnerSubagentDelegate {
                interactions: self_.interactions.clone(),
                member_delivery: false,
                runtime,
                sessions_dir,
                transcript,
                event_tx: self_.event_tx.clone(),
                background_event_tx,
                completion_events,
                child_live_text: self_.child_live_text.clone(),
                #[cfg(test)]
                background_child_started_tx,
                route_api_key_configured,
                provider_api_key_hints,
                api_key_hint,
                background_control_tx,
            }));
        }
        self_
    }

    #[cfg(test)]
    pub(crate) fn with_subagent_runtime_test_hooks(
        self,
        runtime: SubagentPool,
        sessions_dir: PathBuf,
        route_api_key_configured: indexmap::IndexMap<String, bool>,
        provider_api_key_hints: indexmap::IndexMap<String, String>,
        api_key_hint: String,
        background_control_tx: Option<
            tokio::sync::mpsc::UnboundedSender<super::engine::SessionEngineControl>,
        >,
        background_event_tx: Option<SessionTransportEventSender>,
        background_child_started_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Self {
        self.with_subagent_runtime_inner(
            runtime,
            sessions_dir,
            route_api_key_configured,
            provider_api_key_hints,
            api_key_hint,
            background_control_tx,
            background_event_tx,
            None,
            Some(background_child_started_tx),
        )
    }

    pub(crate) fn install_swarm(
        &self,
        agent: &mut Agent,
        prepared: crate::session::subagent::PreparedSwarm,
    ) {
        let delegate = self
            .subagent_delegate
            .as_ref()
            .expect("configured subagent runtime");
        agent.set_subagent_delegate(delegate.clone());
        delegate.install_swarm(agent, prepared);
    }

    pub(crate) fn prepare_subagent_runtime(&self, agent: &mut Agent) -> Result<()> {
        if let Some(delegate) = self.subagent_delegate.clone() {
            agent.set_subagent_delegate(delegate);
        }
        agent.prepare_subagent_runtime()
    }

    async fn prepare_turn_runtime(&self, agent: &mut Agent) -> Result<()> {
        if self.child_session_id.is_none() || agent.starts_from_member_wakeup() {
            load_turn_instructions(agent).await?;
        }
        self.prepare_subagent_runtime(agent)
    }

    #[cfg(test)]
    pub(crate) fn install_subagent_delegate_for_test(&self, agent: &mut Agent) {
        if let Some(delegate) = self.subagent_delegate.clone() {
            agent.set_subagent_delegate(delegate);
        }
    }
}

impl AgentRunner {
    #[cfg(test)]
    pub fn new(event_tx: SessionTransportEventSender) -> Self {
        Self {
            event_tx: Some(event_tx),
            interactions: Interactions::default(),
            session_title_event_tx: None,
            transcript: None,
            event_mode: SessionTransportEventMode::Emit,
            child_session_id: None,
            permission_origin: None,
            parent_tool_call_id: None,
            subagent_delegate: None,
            child_live_text: None,
        }
    }

    pub fn with_transcript(
        event_tx: SessionTransportEventSender,
        transcript: Arc<Mutex<TranscriptRecorder>>,
    ) -> Self {
        Self {
            event_tx: Some(event_tx),
            interactions: Interactions::default(),
            session_title_event_tx: None,
            transcript: Some(transcript),
            event_mode: SessionTransportEventMode::Emit,
            child_session_id: None,
            permission_origin: None,
            parent_tool_call_id: None,
            subagent_delegate: None,
            child_live_text: None,
        }
    }

    pub fn with_child_live_text(mut self, child_live_text: ChildLiveText) -> Self {
        self.child_live_text = Some(child_live_text);
        self
    }

    pub fn with_session_title_event_sender(
        mut self,
        event_tx: SessionTransportEventSender,
    ) -> Self {
        self.session_title_event_tx = Some(event_tx);
        self
    }

    pub fn silent_with_transcript(transcript: Arc<Mutex<TranscriptRecorder>>) -> Self {
        Self {
            event_tx: None,
            interactions: Interactions::default(),
            session_title_event_tx: None,
            transcript: Some(transcript),
            event_mode: SessionTransportEventMode::SilentDenyPermissions,
            child_session_id: None,
            permission_origin: None,
            parent_tool_call_id: None,
            subagent_delegate: None,
            child_live_text: None,
        }
    }

    pub(crate) fn headless_child(
        transcript: Arc<Mutex<TranscriptRecorder>>,
        child_session_id: String,
    ) -> Self {
        Self {
            child_session_id: Some(child_session_id),
            ..Self::silent_with_transcript(transcript)
        }
    }

    pub fn child_streaming_with_transcript(
        transcript: Arc<Mutex<TranscriptRecorder>>,
        event_tx: SessionTransportEventSender,
        child_session_id: impl Into<String>,
    ) -> Self {
        Self {
            event_tx: Some(event_tx),
            interactions: Interactions::default(),
            session_title_event_tx: None,
            transcript: Some(transcript),
            event_mode: SessionTransportEventMode::SilentDenyPermissions,
            child_session_id: Some(child_session_id.into()),
            permission_origin: None,
            parent_tool_call_id: None,
            subagent_delegate: None,
            child_live_text: None,
        }
    }

    pub fn child_streaming_with_permission_passthrough(
        transcript: Arc<Mutex<TranscriptRecorder>>,
        event_tx: SessionTransportEventSender,
        child_session_id: impl Into<String>,
        permission_origin: impl Into<String>,
        parent_tool_call_id: Option<String>,
    ) -> Self {
        Self {
            event_tx: Some(event_tx),
            interactions: Interactions::default(),
            session_title_event_tx: None,
            transcript: Some(transcript),
            event_mode: SessionTransportEventMode::Emit,
            child_session_id: Some(child_session_id.into()),
            permission_origin: Some(permission_origin.into()),
            parent_tool_call_id,
            subagent_delegate: None,
            child_live_text: None,
        }
    }

    pub(crate) async fn run_child_turn(&self, agent: &mut Agent, prompt: String) -> Result<String> {
        let prompt = if agent.starts_from_member_wakeup() {
            if let Some(message) = agent.take_member_message()? {
                UserMessageContent::from_agent(message)
            } else {
                let result = agent
                    .take_member_result()?
                    .ok_or_else(|| anyhow!("member wake has no pending work"))?;
                super::tasks::delivery::BackgroundCompletion::Subagent(Ok(result))
                    .start(self, agent)?;
                return self
                    .run_background_continuation(agent, &Mutex::default(), None)
                    .await;
            }
        } else {
            UserMessageContent::from(prompt)
        };
        self.run_prompt(
            agent,
            UserMessageSubmission::new("child-stream-prompt", prompt),
        )
        .await
    }

    pub async fn run_prompt(
        &self,
        agent: &mut Agent,
        prompt: UserMessageSubmission,
    ) -> Result<String> {
        self.run_prompt_with_continuations(agent, prompt, &Mutex::default(), None)
            .await
    }

    fn start_turn(
        &self,
        agent: &mut Agent,
        trigger: TranscriptEvent,
        mut user: Option<UserMessageEvent>,
    ) -> Result<Option<UserMessageEvent>> {
        let mut checkout = None;
        agent
            .begin_turn(|start| {
                self.record(|recorder| {
                    let before = recorder.records().len();
                    let sequence = persist_turn_start(recorder, trigger, start)?;
                    if let Some(event) = &mut user {
                        event.message_id = Some(format!("seq-{sequence}"));
                    }
                    if let Some(sender) = self.event_tx.as_ref().filter(|sender| sender.is_child())
                        && let Some(event) = user.take()
                    {
                        let _ = sender.send(SessionTransportEvent::UserMessage(event));
                    }
                    checkout = crate::projection::latest_checkout(&recorder.records()[before..])
                        .map(|(id, sequence)| (id.to_owned(), sequence));
                    Ok(())
                })
            })
            .or_else(|error| self.finish_with_error(error))?;
        if let Some((branch, revision)) = checkout {
            agent.adopt_fork(branch, revision);
        }
        if self.child_session_id.is_none() {
            self.emit(SessionTransportEvent::TurnStarted)?;
        }
        Ok(user)
    }

    pub(crate) fn start_background_turn(
        &self,
        agent: &mut Agent,
        text: String,
        source: InternalContinuationSource,
    ) -> Result<()> {
        if let Some(transcript) = self.transcript.clone() {
            agent.clear_logical_checkpoint_candidate_provider();
            agent.set_runtime_snapshot_provider(Arc::new(move || {
                let transcript = transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                Ok(
                    crate::projection::project_recorded_runtime_restore_snapshot(
                        transcript.session_id().to_string(),
                        transcript.records().to_vec(),
                        crate::projection::SessionContextCursor {
                            branch_id: transcript.current_context_branch_id().map(str::to_string),
                            leaf_sequence: None,
                        },
                        &[],
                    )?
                    .snapshot,
                )
            }));
        }
        let redaction_enabled = agent.redaction_enabled();
        self.record(|recorder| recorder.record_session_redaction(redaction_enabled))
            .or_else(|error| self.finish_with_error(error))?;
        let text = agent
            .prepare_text(&text)
            .or_else(|error| self.finish_with_error(error))?;
        self.start_turn(
            agent,
            TranscriptEvent::InternalContinuation {
                text: text.clone(),
                source,
            },
            None,
        )?;
        agent
            .append_prepared_history_item(
                crate::agent::request_builder::HistoryItem::internal_continuation(text),
            )
            .or_else(|error| self.finish_with_error(error))
    }

    pub(crate) async fn run_background_continuation(
        &self,
        agent: &mut Agent,
        updates: &Mutex<TurnUpdates>,
        boundaries: Option<super::scheduler::TurnBoundaries>,
    ) -> Result<String> {
        self.prepare_turn_runtime(agent)
            .await
            .or_else(|error| self.finish_with_error(error))?;
        self.run_started_turn(agent, UserMessageContent::default(), updates, boundaries)
            .await
    }

    pub(crate) async fn run_prompt_with_continuations(
        &self,
        agent: &mut Agent,
        mut prompt: UserMessageSubmission,
        updates: &Mutex<TurnUpdates>,
        boundaries: Option<super::scheduler::TurnBoundaries>,
    ) -> Result<String> {
        resolve_input_skills(
            &mut prompt.content,
            agent.guidance().map(|guidance| guidance.skills.as_ref()),
        )
        .or_else(|error| self.finish_with_error(error))?;
        let prompt_content = prompt.content.clone();
        if let Some(transcript) = self.transcript.clone() {
            agent.clear_logical_checkpoint_candidate_provider();
            agent.set_runtime_snapshot_provider(Arc::new(move || {
                let transcript = transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                Ok(
                    crate::projection::project_recorded_runtime_restore_snapshot(
                        transcript.session_id().to_string(),
                        transcript.records().to_vec(),
                        crate::projection::SessionContextCursor {
                            branch_id: transcript.current_context_branch_id().map(str::to_string),
                            leaf_sequence: None,
                        },
                        &[],
                    )?
                    .snapshot,
                )
            }));
        } else {
            agent.clear_runtime_snapshot_provider();
            agent.clear_logical_checkpoint_candidate_provider();
        }
        let prompt_content = agent
            .prepare_user_content(prompt_content)
            .await
            .or_else(|error| self.finish_with_error(error))?;
        let redaction_enabled = agent.redaction_enabled();
        self.record(|recorder| recorder.record_session_redaction(redaction_enabled))
            .or_else(|error| self.finish_with_error(error))?;
        let pending_title = self
            .pending_session_title(agent)
            .or_else(|error| self.finish_with_error(error))?;
        let user_event = self.start_turn(
            agent,
            TranscriptEvent::UserMessage {
                content: prompt_content.clone(),
            },
            Some(UserMessageEvent::from_submission(prompt.clone())),
        )?;
        self.advance_context()
            .or_else(|error| self.finish_with_error(error))?;
        if let Some(event) = user_event {
            self.emit(SessionTransportEvent::UserMessage(event))?;
        }
        if let Err(error) = self.prepare_turn_runtime(agent).await {
            if self.transcript.is_some()
                && let Err(reload) = agent.reload_runtime_snapshot_from_provider()
            {
                return self.finish_with_error(anyhow!(
                    "{error:#} (failed to reload committed input: {reload:#})"
                ));
            }
            return self.finish_with_error(error);
        }
        if let Some((session_id, mut title_agent)) = pending_title {
            if let Err(error) = self
                .record_initial_session_title(&session_id, &prompt.content.text, redaction_enabled)
                .await
            {
                warn!(error = %error, session_id, "failed to record initial session title");
            }
            let transcript = self.transcript.as_ref().map(Arc::downgrade);
            let event_tx = self
                .session_title_event_tx
                .clone()
                .or_else(|| self.event_tx.clone());
            let prompt = prompt_content.text.clone();
            let title_redaction_enabled = redaction_enabled;
            let title_session_id = session_id.clone();
            tokio::spawn(async move {
                match title_agent.generate_session_title(&prompt).await {
                    Ok(title) => {
                        let title = match mask_session_title(
                            title,
                            title_redaction_enabled,
                            &title_session_id,
                        )
                        .await
                        {
                            Ok(title) => title,
                            Err(error) => {
                                warn!(error = %error, session_id, "failed to mask generated session title");
                                return;
                            }
                        };
                        let Some(transcript) =
                            transcript.and_then(|transcript| transcript.upgrade())
                        else {
                            return;
                        };
                        let mut recorder = match transcript.lock() {
                            Ok(recorder) => recorder,
                            Err(_) => {
                                warn!(
                                    session_id,
                                    "failed to record session title: transcript recorder poisoned"
                                );
                                return;
                            }
                        };
                        if recorder.session_id() != session_id {
                            return;
                        }
                        if let Err(error) = recorder.record_session_title(title.clone()) {
                            warn!(error = %error, session_id, "failed to persist generated session title");
                        } else if let Err(error) = send_optional_event(
                            &event_tx,
                            SessionTransportEvent::SessionTitleUpdated {
                                session_id: session_id.clone(),
                                title,
                            },
                        ) {
                            warn!(error = %error, session_id, "failed to emit generated session title update");
                        }
                    }
                    Err(error) => {
                        warn!(error = %error, session_id, "failed to generate session title")
                    }
                }
            });
        }

        self.run_started_turn(agent, prompt_content, updates, boundaries)
            .await
    }

    pub(crate) fn review_sink(&self) -> crate::session::permission::ResolutionSink {
        let sender = self.event_tx.clone();
        let child_session_id = self.child_session_id.clone();
        let agent_name = self.permission_origin.clone();
        let parent_tool_call_id = self.parent_tool_call_id.clone();
        super::auto_review::resolution_sink(self.transcript.clone(), move |event| {
            send_scoped_event(
                &sender,
                child_session_id.as_deref(),
                agent_name.as_deref(),
                parent_tool_call_id.as_deref(),
                SessionTransportEvent::PermissionResolved(event),
            )
        })
    }

    async fn run_started_turn(
        &self,
        agent: &mut Agent,
        prompt_content: UserMessageContent,
        updates: &Mutex<TurnUpdates>,
        boundaries: Option<super::scheduler::TurnBoundaries>,
    ) -> Result<String> {
        let event_mode = self.event_mode;
        let mut feedback = Feedback::new(self);
        let response = {
            let mut handlers = agent.interaction_guard(self.review_sink(), {
                let sender = self.event_tx.clone();
                let interactions = self.interactions.clone();
                let child_session_id = self.child_session_id.clone();
                let transcript = self.transcript.clone();
                move |request| {
                    let transcript = transcript.clone();
                    let sender = sender.clone();
                    let interactions = interactions.clone();
                    let child_session_id = child_session_id.clone();
                    async move {
                        if matches!(event_mode, SessionTransportEventMode::SilentDenyPermissions) {
                            if sender.is_none() && child_session_id.is_some() {
                                return Err(anyhow!(
                                    "question tool requires an interactive runtime; received {} question(s)",
                                    request.questions.len()
                                ));
                            }
                            return Err(anyhow!(
                                "question tool is unavailable while this runtime is auto-denying interactive requests"
                            ));
                        }

                        let _waiting = observe_user_wait(&transcript)?;
                        interactions.question(sender, request, child_session_id).await
                    }
                }
            });
            super::scheduler::run_turn(
                handlers.agent(),
                prompt_content,
                updates,
                boundaries.clone(),
                |delta| std::future::ready(self.emit_delta(delta)),
                |event| std::future::ready(feedback.apply(event)),
                |request| self.approve(request),
                |message, start| self.record_member_message(message, start),
            )
            .await
        };
        if boundaries
            .as_ref()
            .is_some_and(super::scheduler::TurnBoundaries::interrupted)
        {
            return response;
        }
        match response {
            Ok(message) => {
                self.advance_context()
                    .or_else(|error| self.finish_with_error(error))?;
                self.emit(SessionTransportEvent::AssistantDone { message_id: None })?;
                self.emit(SessionTransportEvent::Done)?;
                Ok(message)
            }
            Err(error) => {
                let event = ErrorEvent::from_error(&error);
                if let Err(record_error) =
                    self.record(|recorder| recorder.record_error_event(&event))
                {
                    let composite_message = format!(
                        "{} (additionally failed to record transcript error: {})",
                        event.recorded_message(),
                        record_error
                    );
                    return self.finish_with_error(anyhow!(composite_message));
                }
                if let Err(projection_error) = self.advance_context() {
                    let composite = anyhow!(
                        "{} (additionally failed context projection: {})",
                        event.recorded_message(),
                        projection_error
                    );
                    return self.finish_with_error(composite);
                }
                self.emit(SessionTransportEvent::Error(event))?;
                self.emit(SessionTransportEvent::Done)?;
                Err(error)
            }
        }
    }

    async fn approve(&self, request: PermissionRequest) -> Result<PermissionApproval> {
        if matches!(
            self.event_mode,
            SessionTransportEventMode::SilentDenyPermissions
        ) {
            let reason = if self.event_tx.is_none() && self.child_session_id.is_some() {
                Some("Denied in headless child execution".to_owned())
            } else {
                permission_resolution_event(&request, PermissionResponse::Deny).reason
            };
            self.record(|recorder| {
                recorder.record_permission_decision_details(
                    request.call_id,
                    request.tool,
                    request.args,
                    false,
                    reason,
                )
            })?;
            return Ok(PermissionApproval::Deny);
        }

        let waiting = observe_user_wait(&self.transcript)?;
        let response = self
            .interactions
            .permission(
                self.event_tx.clone(),
                permission_request_event(&request, self.permission_origin.as_deref()),
                self.child_session_id.clone(),
                self.permission_origin.clone(),
                self.parent_tool_call_id.clone(),
            )
            .await?;
        drop(waiting);
        let resolution = permission_resolution_event(&request, response);
        self.record(|recorder| {
            recorder.record_permission_decision_details(
                request.call_id,
                request.tool,
                request.args,
                response.allowed(),
                resolution.reason.clone(),
            )
        })?;
        self.advance_context()?;
        self.emit(SessionTransportEvent::PermissionResolved(resolution))?;
        Ok(match response {
            PermissionResponse::AllowOnce => PermissionApproval::AllowOnce,
            PermissionResponse::AllowAlways => PermissionApproval::AllowAlways,
            PermissionResponse::Deny => PermissionApproval::Deny,
        })
    }

    async fn record_initial_session_title(
        &self,
        session_id: &str,
        text: &str,
        redaction_enabled: bool,
    ) -> Result<()> {
        let title = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect::<String>()
            .trim()
            .to_string();
        if title.is_empty() {
            return Ok(());
        }
        let title = mask_session_title(title, redaction_enabled, session_id).await?;
        self.record(|recorder| recorder.record_session_title(title.clone()))?;
        self.emit_session_title_updated(session_id.to_string(), title)
    }

    fn emit_session_title_updated(&self, session_id: String, title: String) -> Result<()> {
        send_optional_event(
            &self
                .session_title_event_tx
                .as_ref()
                .or(self.event_tx.as_ref())
                .cloned(),
            SessionTransportEvent::SessionTitleUpdated { session_id, title },
        )
    }

    #[cfg(test)]
    pub fn record_model_changed(&self, previous_model: &str, new_model: &str) -> Result<()> {
        self.record(|recorder| {
            recorder.record_model_changed(previous_model.to_string(), new_model.to_string())
        })
    }

    #[cfg(test)]
    pub fn record_permission_mode_changed(
        &self,
        previous_mode: &str,
        new_mode: &str,
    ) -> Result<()> {
        self.record(|recorder| {
            recorder.record_permission_mode_changed(previous_mode.to_string(), new_mode.to_string())
        })
    }

    fn record_member_message(
        &self,
        message: &UserMessageContent,
        start: TurnStartedEvent,
    ) -> Result<()> {
        let mut event = UserMessageEvent::from_submission(UserMessageSubmission::new(
            crate::session::subagent::generate_message_id(),
            message.clone(),
        ));
        record_transcript(&self.transcript, |recorder| {
            // A member handoff starts a new journal turn without closing the running session.
            let previous_end = recorder.records().iter().rev().find_map(|record| {
                matches!(record.event, TranscriptEvent::TurnFinalized(_))
                    .then_some(record.timestamp_ms as u64)
            });
            let sequence = persist_turn_start(
                recorder,
                TranscriptEvent::UserMessage {
                    content: message.clone(),
                },
                start,
            )?;
            if let (Some(finished_at_ms), Some(record)) = (previous_end, recorder.records().last())
            {
                event.handoff = Some(crate::session::event::TurnHandoff {
                    finished_at_ms,
                    started_at_ms: record.timestamp_ms as u64,
                });
            }
            event.message_id = Some(format!("seq-{sequence}"));
            event.content = UserMessageContent::from_agent(
                crate::session::redact::restore_session_text(recorder.session_id(), &message.text),
            );
            self.emit(SessionTransportEvent::UserMessage(event))
        })?;
        self.advance_context()
    }

    fn advance_context(&self) -> Result<()> {
        emit_context_projection_updates(
            &self.event_tx,
            &self.transcript,
            self.child_session_id.as_deref(),
            self.permission_origin.as_deref(),
            self.parent_tool_call_id.as_deref(),
        )
    }

    fn emit_delta(&self, delta: &str) -> Result<()> {
        if let (Some(live_text), Some(child_session_id)) =
            (&self.child_live_text, &self.child_session_id)
        {
            live_text.append(child_session_id, delta);
        }
        self.emit(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new(delta),
        ))
    }

    fn emit(&self, event: SessionTransportEvent) -> Result<()> {
        if let Some(child_session_id) = &self.child_session_id
            && let Some(live_text) = &self.child_live_text
        {
            clear_live_text_at_child_terminal(live_text, child_session_id, &event);
        }
        send_scoped_event(
            &self.event_tx,
            self.child_session_id.as_deref(),
            self.permission_origin.as_deref(),
            self.parent_tool_call_id.as_deref(),
            event,
        )
    }

    fn record<F>(&self, f: F) -> Result<()>
    where
        F: FnOnce(&mut TranscriptRecorder) -> Result<()>,
    {
        record_transcript(&self.transcript, f)
    }

    fn finish_with_error<T>(&self, error: anyhow::Error) -> Result<T> {
        self.emit(SessionTransportEvent::Error(ErrorEvent::from_error(&error)))?;
        self.emit(SessionTransportEvent::Done)?;
        Err(error)
    }

    fn pending_session_title(&self, agent: &Agent) -> Result<Option<(String, Agent)>>
where {
        if self.child_session_id.is_some() {
            return Ok(None);
        }
        let Some(transcript) = &self.transcript else {
            return Ok(None);
        };

        let (session_id, path) = {
            let recorder = transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            if recorder.is_in_memory() {
                return Ok(None);
            }
            (
                recorder.session_id().to_string(),
                recorder.path().to_path_buf(),
            )
        };
        let already_asked = any_record_where(&path, |record| {
            record_is_user_message(record) || record_is_session_title(record)
        })?;
        if already_asked {
            return Ok(None);
        }

        Ok(Some((session_id, agent.session_title_agent())))
    }
}

/// A child's streaming tail is only meaningful while its turn is live; drop it
/// when the producer emits a terminal event so no partial text outlives the turn.
pub(crate) fn clear_live_text_at_child_terminal(
    live_text: &ChildLiveText,
    child_session_id: &str,
    event: &SessionTransportEvent,
) {
    if matches!(
        event,
        SessionTransportEvent::AssistantDone { .. }
            | SessionTransportEvent::Error(_)
            | SessionTransportEvent::Done
    ) {
        live_text.clear(child_session_id);
    }
}

/// Source for [`subagent_event_sender`]. A bare sender carries no live text; a
/// sender paired with [`ChildLiveText`] lets the child runner own its buffer.
pub(crate) struct SubagentEventSenderSource {
    interactions: Interactions,
    event_tx: SessionTransportEventSender,
    child_live_text: Option<ChildLiveText>,
}

impl From<SessionTransportEventSender> for SubagentEventSenderSource {
    fn from(event_tx: SessionTransportEventSender) -> Self {
        Self {
            event_tx,
            child_live_text: None,
            interactions: Interactions::default(),
        }
    }
}

impl
    From<(
        SessionTransportEventSender,
        Option<ChildLiveText>,
        Interactions,
    )> for SubagentEventSenderSource
{
    fn from(
        (event_tx, child_live_text, interactions): (
            SessionTransportEventSender,
            Option<ChildLiveText>,
            Interactions,
        ),
    ) -> Self {
        Self {
            event_tx,
            child_live_text,
            interactions,
        }
    }
}

pub(crate) fn subagent_event_sender(
    source: impl Into<SubagentEventSenderSource>,
) -> SubagentEventSender {
    let source = source.into();
    build_subagent_event_sender(source.event_tx, source.child_live_text, source.interactions)
}

fn build_subagent_event_sender(
    event_tx: SessionTransportEventSender,
    child_live_text: Option<ChildLiveText>,
    interactions: Interactions,
) -> SubagentEventSender {
    let status_tx = event_tx.clone();
    let error_tx = event_tx.clone();
    SubagentEventSender::new(
        Arc::new(move |message| {
            let _ = status_tx.send(SessionTransportEvent::Notice(NoticeEvent::info(message)));
            Ok(())
        }),
        Arc::new(move |message| {
            let _ = error_tx.send(SessionTransportEvent::Error(ErrorEvent::new(message)));
            Ok(())
        }),
        Arc::new(
            move |agent,
                  prompt,
                  transcript,
                  child_session_id,
                  permission_origin,
                  parent_tool_call_id| {
                let runner: AgentRunner = if let Some(permission_origin) = permission_origin {
                    AgentRunner::child_streaming_with_permission_passthrough(
                        transcript,
                        event_tx.clone(),
                        child_session_id,
                        permission_origin,
                        parent_tool_call_id,
                    )
                } else {
                    AgentRunner::child_streaming_with_transcript(
                        transcript,
                        event_tx.clone(),
                        child_session_id,
                    )
                };
                let runner = runner.with_interactions(interactions.clone());
                let runner = match child_live_text.as_ref() {
                    Some(live_text) => runner.with_child_live_text(live_text.clone()),
                    None => runner,
                };
                Box::pin(async move {
                    let mut agent = agent;
                    runner.run_child_turn(&mut agent, prompt).await
                })
            },
        ),
    )
}

async fn mask_session_title(
    title: String,
    redaction_enabled: bool,
    session_id: &str,
) -> Result<String> {
    if !redaction_enabled {
        return Ok(title);
    }
    let Some(redactor) = crate::session::redact::installed() else {
        return Ok(title);
    };
    let session_id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        crate::session::redact::mask_text(&redactor, Some(&session_id), &title)
    })
    .await
    .map_err(|error| anyhow!("masking task failed: {error}"))?
}

#[cfg(test)]
#[path = "../../tests/internal/session/runner/runner_tests.rs"]
mod tests;
