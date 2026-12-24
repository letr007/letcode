use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};

use crate::agent::{Agent, AgentEvent};
use crate::event_store::{TranscriptEvent, read_records_allow_partial_tail};
use crate::permission::{PermissionApproval, PermissionRequest};
use crate::session::TranscriptRecorder;
use crate::session::journal::persist_agent_event;
use crate::session::journal::persist_turn_start;

type SubagentPromptFuture = Pin<Box<dyn Future<Output = Result<String>> + Send>>;
type EmitFn = Arc<dyn Fn(String) -> Result<()> + Send + Sync>;
const HEADLESS_CHILD_PERMISSION_DENIED_REASON: &str = "Denied in headless child execution";
type PromptFn = Arc<
    dyn Fn(
            Agent,
            String,
            Arc<Mutex<TranscriptRecorder>>,
            String,
            Option<String>,
            Option<String>,
        ) -> SubagentPromptFuture
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct SubagentEventSender {
    emit_status: EmitFn,
    emit_error: EmitFn,
    run_prompt: PromptFn,
    parent_tool_call_id: Option<String>,
}

impl SubagentEventSender {
    pub fn new(emit_status: EmitFn, emit_error: EmitFn, run_prompt: PromptFn) -> Self {
        Self {
            emit_status,
            emit_error,
            run_prompt,
            parent_tool_call_id: None,
        }
    }

    pub fn with_parent_tool_call_id(mut self, parent_tool_call_id: Option<String>) -> Self {
        self.parent_tool_call_id = parent_tool_call_id;
        self
    }

    pub fn emit_status(&self, message: String) -> Result<()> {
        (self.emit_status)(message)
    }

    pub fn emit_error(&self, message: String) -> Result<()> {
        (self.emit_error)(message)
    }

    pub async fn run_child_prompt(
        &self,
        agent: Agent,
        prompt: String,
        transcript: Arc<Mutex<TranscriptRecorder>>,
        child_session_id: String,
        permission_origin: Option<String>,
    ) -> Result<String> {
        (self.run_prompt)(
            agent,
            prompt,
            transcript,
            child_session_id,
            permission_origin,
            self.parent_tool_call_id.clone(),
        )
        .await
    }
}

pub async fn run_child_prompt(
    mut agent: Agent,
    mut prompt: String,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    sender: Option<SubagentEventSender>,
    child_session_id: String,
    permission_origin: Option<String>,
) -> Result<String> {
    if agent.starts_from_member_message() {
        prompt = agent
            .take_member_message()?
            .ok_or_else(|| anyhow!("member message run has no pending work"))?;
    }
    if let Some(sender) = sender {
        return sender
            .run_child_prompt(
                agent,
                prompt,
                transcript,
                child_session_id,
                permission_origin,
            )
            .await;
    }

    {
        let runtime_transcript = Arc::clone(&transcript);
        agent.set_runtime_snapshot_provider(Arc::new(move || {
            let recorder = runtime_transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            let records = read_records_allow_partial_tail(recorder.path())?;
            Ok(crate::projection::project_runtime_restore_snapshot(
                recorder.session_id().to_string(),
                records,
                crate::projection::SessionContextCursor {
                    branch_id: recorder.current_context_branch_id().map(str::to_string),
                    leaf_sequence: None,
                },
                &[],
            )?
            .snapshot)
        }));
    }

    let user_transcript = transcript.clone();
    agent.set_member_message_recorder(Arc::new(move |message, start| {
        record_transcript(&user_transcript, |recorder| {
            persist_turn_start(
                recorder,
                TranscriptEvent::UserMessage {
                    content: message.clone(),
                },
                start,
            )
            .map(|_| ())
        })
    }));
    let prompt = agent
        .prepare_user_content(crate::user_content::UserMessageContent::from(prompt))
        .await?;
    let redaction_enabled = agent.redaction_enabled();
    agent.begin_turn(|start| {
        record_transcript(&transcript, |recorder| {
            recorder.record_session_redaction(redaction_enabled)?;
            persist_turn_start(
                recorder,
                TranscriptEvent::UserMessage {
                    content: prompt.clone(),
                },
                start,
            )
            .map(|_| ())
        })
    })?;

    if agent.starts_from_member_message() {
        crate::session::runner::load_turn_instructions(&mut agent).await?;
    }
    let response = agent
        .run_prepared_stream_content_with_interactions_async(
            prompt,
            |_| async { Ok(()) },
            {
                let transcript = Arc::clone(&transcript);
                move |event| {
                    let transcript = Arc::clone(&transcript);
                    async move {
                        // Permission decisions are independent of AgentEvent journaling.
                        record_transcript(&transcript, |recorder| {
                            persist_agent_event(recorder, &event).map(|_| ())
                        })?;
                        match event {
                            AgentEvent::ContextCompactionStarted { .. }
                            | AgentEvent::ContextCompactionNoProgress(_)
                            | AgentEvent::ContextCompactionFailed { .. }
                            | AgentEvent::ContextCompactionDelta { .. }
                            | AgentEvent::TokenUsageUpdated { .. }
                            | AgentEvent::LlmRequestTelemetry(_)
                            | AgentEvent::FastModeChanged { .. }
                            | AgentEvent::LlmRetryScheduled(_)
                            | AgentEvent::LlmRetryStarted(_) => {}
                            AgentEvent::ModelStreamIssue { .. }
                            | AgentEvent::AssistantMessage { .. }
                            | AgentEvent::AssistantToolCallBatch { .. }
                            | AgentEvent::InternalContinuation { .. }
                            | AgentEvent::ReasoningDelta { .. }
                            | AgentEvent::ReasoningDone { .. }
                            | AgentEvent::ToolCallPending { .. }
                            | AgentEvent::ToolCallStarted { .. }
                            | AgentEvent::ToolCallCancelled { .. }
                            | AgentEvent::ToolCallFinished { .. }
                            | AgentEvent::ToolOutputDelta { .. }
                            | AgentEvent::ToolCallBatchFinished
                            | AgentEvent::TodoSnapshotUpdated { .. }
                            | AgentEvent::AutoContinueChanged { .. }
                            | AgentEvent::TurnContinuationBoundary
                            | AgentEvent::AutoContinuationScheduled { .. }
                            | AgentEvent::ValidationAdvisory(_)
                            | AgentEvent::ToolExecutionSummary(_)
                            | AgentEvent::HistoryPublished { .. }
                            | AgentEvent::HistoryApplied { .. }
                            | AgentEvent::ContextCompacted(_)
                            | AgentEvent::TurnFinalized(_) => {}
                        }
                        Ok(())
                    }
                }
            },
            {
                let transcript = Arc::clone(&transcript);
                move |request: PermissionRequest| {
                    let transcript = Arc::clone(&transcript);
                    async move {
                        record_transcript(&transcript, |recorder| {
                            recorder.record_permission_decision_details(
                                request.call_id,
                                request.tool,
                                request.args,
                                false,
                                Some(HEADLESS_CHILD_PERMISSION_DENIED_REASON.into()),
                            )
                        })?;
                        Ok(PermissionApproval::Deny)
                    }
                }
            },
            |request| async move {
                Err(anyhow!(
                    "question tool requires an interactive runtime; received {} question(s)",
                    request.questions.len()
                ))
            },
        )
        .await;

    match response {
        Ok(message) => Ok(message),
        Err(error) => {
            let error_message = format!("{error:#}");
            record_transcript(&transcript, |recorder| {
                recorder.record_error(error_message.clone())
            })
            .map_err(|record_error| {
                anyhow!("{error_message}; failed to record child error: {record_error:#}")
            })?;
            Err(error)
        }
    }
}

pub fn emit_status(sender: &Option<SubagentEventSender>, message: String) {
    if let Some(sender) = sender {
        let _ = sender.emit_status(message);
    }
}

pub fn emit_error(sender: &Option<SubagentEventSender>, message: String) {
    if let Some(sender) = sender {
        let _ = sender.emit_error(message);
    }
}

fn record_transcript<F>(transcript: &Arc<Mutex<TranscriptRecorder>>, f: F) -> Result<()>
where
    F: FnOnce(&mut TranscriptRecorder) -> Result<()>,
{
    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    f(&mut recorder)
}
