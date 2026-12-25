use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;

use crate::agent::Agent;
use crate::session::{AgentRunner, TranscriptRecorder};

type SubagentPromptFuture = Pin<Box<dyn Future<Output = Result<String>> + Send>>;
type EmitFn = Arc<dyn Fn(String) -> Result<()> + Send + Sync>;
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
    pub(super) parent_tool_call_id: Option<String>,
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
    prompt: String,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    sender: Option<SubagentEventSender>,
    child_session_id: String,
    permission_origin: Option<String>,
) -> Result<String> {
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
    AgentRunner::headless_child(transcript, child_session_id)
        .run_child_turn(&mut agent, prompt)
        .await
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
