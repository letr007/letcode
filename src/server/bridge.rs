use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, Sleep};

use crate::fake::FakeClient;
use crate::fast_mode::FastModeTier;
use crate::permission::PermissionMode;
use crate::projection::restore_latest_todo_snapshot;
use crate::request_builder::ModelReasoningEffort;
use crate::session::runner::PermissionResponse;
use crate::session::{
    PermissionRequestEvent, RunnerPermissionRequest, RunnerQuestionRequest, SessionCommand,
    SessionEngineIngress, SessionEvent, SessionTransportEvent, ToolOutcome, TurnOutcome,
};
use crate::tool::mcp::{McpServerCatalogEntry, McpServerStatus};
use crate::tool::{QuestionRequest, QuestionResponse};
use crate::user_content::{UserAttachment, UserMessageContent, UserMessageSubmission};
use crate::workflow_state::TodoStatus;

use super::protocol::{
    ActiveToolView, ActiveTurnStepView, ActiveTurnView, ApiError, ChildSessionView, McpServerView,
    McpToolView, ModelOptionView, PROTOCOL_VERSION, PendingPermissionView, PendingQuestionView,
    PermissionDecisionKind, PromptCompositionView, QueuedPromptView, ServerEventEnvelope,
    ServerSnapshot, SessionMetaView, SessionRunStatus, SessionStatusChange, SettingsSnapshotView,
    ShellStatus, ShellView, SkillCardView, TodoItemView, TokenUsageView, UpdateSettingsRequest,
};
use super::push::{PushManager, PushNotificationPayload};
use super::running_tasks::{RunningTasks, StopOutcome};

const MAX_BUFFER_EVENTS: usize = 3_000;
const MAX_BUFFER_BYTES: usize = 8 * 1024 * 1024;
const COALESCE_WINDOW: Duration = Duration::from_millis(40);
const BROADCAST_CAPACITY: usize = 512;

fn duplicate_shell_result(
    id: &str,
    existing_command: &str,
    command: &str,
) -> Result<bool, ApiError> {
    if existing_command == command {
        Ok(false)
    } else {
        Err(ApiError::conflict(format!(
            "shell request {id} was already submitted with a different command"
        )))
    }
}

fn prompt_composition_views(
    entries: &[crate::agent::PromptCompositionEntry],
) -> Vec<PromptCompositionView> {
    entries
        .iter()
        .map(|entry| PromptCompositionView {
            category: entry.category.clone(),
            estimated_tokens: entry.estimated_tokens,
            segments: entry.segments,
        })
        .collect()
}
const MAX_SEEN_SUBMISSIONS: usize = 512;
const MAX_TOOL_OUTPUT_SNAPSHOT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct ServerInitialState {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub session_title: Option<String>,
    pub model_id: String,
    pub model_label: String,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub permission_mode: String,
    pub fast_mode_tier: Option<FastModeTier>,
    pub fake_client: Option<FakeClient>,
    pub redact_enabled: bool,
    pub skills: Vec<SkillCardView>,
    pub models: Vec<ModelOptionView>,
}

pub(crate) enum ReplayResult {
    Events(Vec<Arc<ServerEventEnvelope>>),
    ResyncRequired {
        latest_seq: u64,
        reason: &'static str,
    },
}

struct BufferedEvent {
    envelope: Arc<ServerEventEnvelope>,
    approx_bytes: usize,
}

struct PendingPermissionEntry {
    view: PendingPermissionView,
    handle: RunnerPermissionRequest,
}

struct PendingQuestionEntry {
    view: PendingQuestionView,
    handle: RunnerQuestionRequest,
}

struct ChildLiveState {
    agent_name: String,
    status: String,
    active_turn: Option<ActiveTurnView>,
    updated_at_ms: u64,
}

struct BridgeState {
    latest_seq: u64,
    oldest_seq: u64,
    workspace_dir: String,
    workspace_name: String,
    git_branch: Option<String>,
    context_branch: Option<String>,
    session: SessionMetaView,
    settings: SettingsSnapshotView,
    active_turn: Option<ActiveTurnView>,
    child_turns: HashMap<String, ChildLiveState>,
    queued_prompts: Vec<QueuedPromptView>,
    shells: Vec<ShellView>,
    pending_shells: HashSet<String>,
    projected_user_submissions: HashSet<String>,
    todos: Vec<TodoItemView>,
    tasks: RunningTasks,
    token_usage: Option<TokenUsageView>,
    pending_permissions: Vec<PendingPermissionView>,
    pending_questions: Vec<PendingQuestionView>,
    ring: VecDeque<BufferedEvent>,
    ring_bytes: usize,
}

impl BridgeState {
    fn new(initial: ServerInitialState) -> Self {
        let workspace_name = initial
            .workspace_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("workspace")
            .to_string();
        let git_branch = read_workspace_git_branch(&initial.workspace_dir);
        Self {
            latest_seq: 0,
            oldest_seq: 1,
            workspace_dir: dunce::simplified(&initial.workspace_dir)
                .display()
                .to_string(),
            workspace_name,
            git_branch,
            context_branch: None,
            session: SessionMetaView {
                id: initial.session_id,
                title: initial.session_title,
                status: SessionRunStatus::Idle,
            },
            settings: SettingsSnapshotView {
                model_id: initial.model_id,
                model_label: initial.model_label,
                reasoning_effort: initial
                    .reasoning_effort
                    .map(|effort| effort.as_str().to_string()),
                permission_mode: initial.permission_mode,
                fast_mode: initial.fast_mode_tier.map(|tier| tier.as_str().to_string()),
                fake_client: initial
                    .fake_client
                    .map(|client| client.as_str().to_string()),
                redact_enabled: initial.redact_enabled,
                redact_status: current_redact_status(initial.redact_enabled),
                mcp_servers: Vec::new(),
                skills: initial.skills,
                models: initial.models,
            },
            active_turn: None,
            child_turns: HashMap::new(),
            queued_prompts: Vec::new(),
            shells: Vec::new(),
            pending_shells: HashSet::new(),
            projected_user_submissions: HashSet::new(),
            todos: Vec::new(),
            tasks: RunningTasks::default(),
            token_usage: None,
            pending_permissions: Vec::new(),
            pending_questions: Vec::new(),
            ring: VecDeque::new(),
            ring_bytes: 0,
        }
    }

    fn snapshot(&self) -> ServerSnapshot {
        ServerSnapshot {
            protocol_version: PROTOCOL_VERSION,
            latest_seq: self.latest_seq,
            oldest_seq: self.oldest_seq,
            workspace_dir: self.workspace_dir.clone(),
            workspace_name: self.workspace_name.clone(),
            git_branch: self.git_branch.clone(),
            context_branch: self.context_branch.clone(),
            session: self.session.clone(),
            settings: self.settings.clone(),
            active_turn: self.active_turn.clone(),
            queued_prompts: self.queued_prompts.clone(),
            shells: self.shells.clone(),
            todos: self.todos.clone(),
            tasks: self.tasks.snapshot(),
            token_usage: self.token_usage.clone(),
            pending_permissions: self.pending_permissions.clone(),
            pending_questions: self.pending_questions.clone(),
        }
    }

    fn push_event(&mut self, event_type: &str, payload: Value) -> Arc<ServerEventEnvelope> {
        self.latest_seq += 1;
        let seq = self.latest_seq;
        let envelope = Arc::new(ServerEventEnvelope {
            seq,
            ts_ms: now_unix_ms(),
            session_id: self.session.id.clone(),
            event_type: event_type.to_string(),
            payload,
        });
        let approx_bytes = serde_json::to_vec(envelope.as_ref())
            .map(|bytes| bytes.len())
            .unwrap_or(256);
        self.ring_bytes += approx_bytes;
        self.ring.push_back(BufferedEvent {
            envelope: envelope.clone(),
            approx_bytes,
        });
        while self.ring.len() > MAX_BUFFER_EVENTS
            || (self.ring_bytes > MAX_BUFFER_BYTES && self.ring.len() > 1)
        {
            if let Some(evicted) = self.ring.pop_front() {
                self.ring_bytes = self.ring_bytes.saturating_sub(evicted.approx_bytes);
            }
        }
        self.oldest_seq = self
            .ring
            .front()
            .map(|item| item.envelope.seq)
            .unwrap_or(self.latest_seq + 1);
        envelope
    }

    fn replay_since(&self, after_seq: u64) -> ReplayResult {
        if after_seq == self.latest_seq {
            return ReplayResult::Events(Vec::new());
        }
        if after_seq > self.latest_seq {
            return ReplayResult::ResyncRequired {
                latest_seq: self.latest_seq,
                reason: "cursor_ahead_of_server",
            };
        }
        let min_resumable = self.oldest_seq.saturating_sub(1);
        if after_seq < min_resumable {
            return ReplayResult::ResyncRequired {
                latest_seq: self.latest_seq,
                reason: "cursor_evicted_from_buffer",
            };
        }
        let events = self
            .ring
            .iter()
            .filter(|item| item.envelope.seq > after_seq)
            .map(|item| item.envelope.clone())
            .collect();
        ReplayResult::Events(events)
    }
}

pub(crate) struct ServerBridge {
    ingress: SessionEngineIngress,
    state: Arc<RwLock<BridgeState>>,
    pending_permissions: Arc<Mutex<HashMap<String, PendingPermissionEntry>>>,
    pending_questions: Arc<Mutex<HashMap<String, PendingQuestionEntry>>>,
    broadcast_tx: broadcast::Sender<Arc<ServerEventEnvelope>>,
    tasks_changed: Notify,
    global_tx: Option<broadcast::Sender<SessionStatusChange>>,
    shutdown_tx: watch::Sender<bool>,
    active_sse_clients: Arc<AtomicUsize>,
    seen_submissions: Mutex<(VecDeque<String>, HashSet<String>)>,
    seen_shells: Mutex<(VecDeque<String>, HashMap<String, String>)>,
    push: Arc<PushManager>,
    next_request_id: Arc<AtomicU64>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl ServerBridge {
    #[cfg(test)]
    pub(crate) fn start(
        ingress: SessionEngineIngress,
        event_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
        initial: ServerInitialState,
        push: Arc<PushManager>,
    ) -> Arc<Self> {
        Self::start_with_shared(
            ingress,
            event_rx,
            initial,
            push,
            Arc::new(AtomicU64::new(1)),
            None,
        )
    }

    pub(crate) fn start_with_shared(
        ingress: SessionEngineIngress,
        event_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
        initial: ServerInitialState,
        push: Arc<PushManager>,
        next_request_id: Arc<AtomicU64>,
        global_tx: Option<broadcast::Sender<SessionStatusChange>>,
    ) -> Arc<Self> {
        let (broadcast_tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (shutdown_tx, _) = watch::channel(false);
        let bridge = Arc::new(Self {
            ingress,
            state: Arc::new(RwLock::new(BridgeState::new(initial))),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            pending_questions: Arc::new(Mutex::new(HashMap::new())),
            broadcast_tx,
            tasks_changed: Notify::new(),
            global_tx,
            shutdown_tx,
            active_sse_clients: Arc::new(AtomicUsize::new(0)),
            seen_submissions: Mutex::new((VecDeque::new(), HashSet::new())),
            seen_shells: Mutex::new((VecDeque::new(), HashMap::new())),
            push,
            next_request_id,
            task: Mutex::new(None),
        });
        let runner = bridge.clone();
        let handle = tokio::spawn(async move {
            runner.run_event_loop(event_rx).await;
        });
        *bridge.task.lock().expect("bridge task lock poisoned") = Some(handle);
        bridge
    }

    pub(crate) fn status(&self) -> SessionRunStatus {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .session
            .status
    }

    pub(crate) fn has_permission(&self, request_id: &str) -> bool {
        self.pending_permissions
            .lock()
            .expect("pending_permissions lock poisoned")
            .contains_key(request_id)
    }

    pub(crate) fn has_question(&self, request_id: &str) -> bool {
        self.pending_questions
            .lock()
            .expect("pending_questions lock poisoned")
            .contains_key(request_id)
    }

    pub(crate) fn status_change_snapshot(&self) -> SessionStatusChange {
        let state = self.state.read().expect("bridge state lock poisoned");
        SessionStatusChange {
            session_id: state.session.id.clone(),
            status: state.session.status,
            title: state.session.title.clone(),
            pending_permissions_count: state.pending_permissions.len(),
            pending_questions_count: state.pending_questions.len(),
            deleted: false,
        }
    }

    pub(crate) fn apply_resumed_metadata(
        &self,
        context_branch: Option<String>,
        todos: Vec<TodoItemView>,
        token_usage: Option<TokenUsageView>,
        mut records: Vec<crate::event_store::TranscriptRecord>,
    ) {
        super::routes::restore_transcript_records(&mut records);
        let shells = super::routes::project_shell_views(&records);
        let mut state = self.state.write().expect("bridge state lock poisoned");
        state.shells = shells;
        state.context_branch = context_branch;
        state.todos = todos;
        state.token_usage = token_usage;
    }

    fn notify_global_status(&self) {
        if let Some(tx) = &self.global_tx {
            let _ = tx.send(self.status_change_snapshot());
        }
    }

    pub(crate) fn snapshot(&self) -> ServerSnapshot {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .snapshot()
    }

    pub(crate) fn refresh_runtime_status(&self, branch: Option<String>) {
        let mut state = self.state.write().expect("bridge state lock poisoned");
        state.git_branch = branch;
        state.settings.redact_status = current_redact_status(state.settings.redact_enabled);
    }

    pub(crate) fn current_session_id(&self) -> String {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .session
            .id
            .clone()
    }

    pub(crate) fn has_unconfirmed_submission(&self) -> bool {
        let state = self.state.read().expect("bridge state lock poisoned");
        !state.projected_user_submissions.is_empty() || !state.pending_shells.is_empty()
    }

    pub(crate) fn child_active_turn(&self, child_session_id: &str) -> Option<ActiveTurnView> {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .child_turns
            .get(child_session_id)
            .and_then(|entry| entry.active_turn.clone())
    }

    pub(crate) fn live_children(&self) -> Vec<ChildSessionView> {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .child_turns
            .iter()
            .map(|(child_id, entry)| ChildSessionView {
                child_session_id: child_id.clone(),
                agent_name: entry.agent_name.clone(),
                status: entry.status.clone(),
                summary: String::new(),
                timestamp_ms: entry.updated_at_ms,
                pool_ordinal: 0,
            })
            .collect()
    }

    pub(crate) fn replay_and_subscribe(
        &self,
        after_seq: Option<u64>,
    ) -> (
        u64,
        Option<ReplayResult>,
        broadcast::Receiver<Arc<ServerEventEnvelope>>,
    ) {
        let rx = self.broadcast_tx.subscribe();
        let state = self.state.read().expect("bridge state lock poisoned");
        let latest_seq = state.latest_seq;
        let replay = after_seq.map(|cursor| state.replay_since(cursor));
        (latest_seq, replay, rx)
    }

    pub(crate) fn register_sse_client(self: &Arc<Self>) -> SseClientGuard {
        self.active_sse_clients.fetch_add(1, Ordering::AcqRel);
        SseClientGuard {
            counter: self.active_sse_clients.clone(),
        }
    }

    pub(crate) fn submit_prompt(
        &self,
        submission_id: String,
        text: String,
        attachments: Vec<UserAttachment>,
        selected_skills: Vec<String>,
    ) -> Result<bool, ApiError> {
        let submission_id = submission_id.trim().to_string();
        if submission_id.is_empty() {
            return Err(ApiError::bad_request("submission_id must not be empty"));
        }
        let mut content = UserMessageContent::new(text, attachments);
        let mut seen_skills = HashSet::new();
        for skill in selected_skills {
            let trimmed = skill.trim();
            if !trimmed.is_empty() && seen_skills.insert(trimmed.to_string()) {
                content.selected_skills.push(trimmed.to_string());
            }
        }
        if content.is_empty() {
            return Err(ApiError::bad_request(
                "prompt must include text, attachments or skills",
            ));
        }
        if !self.mark_submission_seen(&submission_id) {
            return Ok(false);
        }
        let submission = UserMessageSubmission::new(submission_id.clone(), content.clone());
        let attachments = content
            .attachments
            .iter()
            .map(|att| json!({ "id": att.id, "label": att.label, "mime": att.mime }))
            .collect::<Vec<_>>();
        {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            self.submit_command(SessionCommand::SubmitPrompt(submission))?;
            let envelope = if state.session.status == SessionRunStatus::Idle
                && state.queued_prompts.is_empty()
            {
                if state.projected_user_submissions.len() >= MAX_SEEN_SUBMISSIONS {
                    state.projected_user_submissions.clear();
                }
                state
                    .projected_user_submissions
                    .insert(submission_id.clone());
                state.push_event(
                    "user_message",
                    json!({
                        "message_id": Value::Null,
                        "submission_id": submission_id,
                        "text": content.text,
                        "attachments": attachments,
                        "queued": false,
                    }),
                )
            } else {
                let view = QueuedPromptView {
                    submission_id,
                    text: content.text,
                    attachment_count: content.attachments.len(),
                };
                state.queued_prompts.push(view.clone());
                state.push_event(
                    "queued_prompt_accepted",
                    serde_json::to_value(&view).unwrap(),
                )
            };
            let _ = self.broadcast_tx.send(envelope);
        }
        Ok(true)
    }

    pub(crate) fn retry_message(
        &self,
        session_id: &str,
        target_entry_id: String,
        submission_id: String,
        content: UserMessageContent,
    ) -> Result<bool, ApiError> {
        self.ensure_idle()?;
        let submission_id = submission_id.trim().to_string();
        if submission_id.is_empty() {
            return Err(ApiError::bad_request("submission_id must not be empty"));
        }
        let target_entry_id = target_entry_id.trim().to_string();
        if target_entry_id.is_empty() {
            return Err(ApiError::bad_request("target_entry_id must not be empty"));
        }
        let current = self.current_session_id();
        if session_id != "current" && session_id != current {
            return Err(ApiError::conflict("the active session has changed"));
        }
        if !self.mark_submission_seen(&submission_id) {
            return Ok(false);
        }
        self.submit_command(SessionCommand::SubmitPromptFromHistory {
            target_entry_id,
            prompt: UserMessageSubmission::new(submission_id, content),
        })?;
        Ok(true)
    }

    fn mark_submission_seen(&self, submission_id: &str) -> bool {
        let mut seen = self
            .seen_submissions
            .lock()
            .expect("seen_submissions lock poisoned");
        if !seen.1.insert(submission_id.to_string()) {
            return false;
        }
        seen.0.push_back(submission_id.to_string());
        while seen.0.len() > MAX_SEEN_SUBMISSIONS {
            if let Some(evicted) = seen.0.pop_front() {
                seen.1.remove(&evicted);
            }
        }
        true
    }

    pub(crate) fn cancel_queued_prompt(&self, submission_id: String) -> Result<(), ApiError> {
        if submission_id.trim().is_empty() {
            return Err(ApiError::bad_request("submission_id must not be empty"));
        }
        self.ingress
            .cancel_prompt(submission_id)
            .map_err(|error| ApiError::internal(error.to_string()))
    }

    pub(crate) fn shells(&self) -> Vec<ShellView> {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .shells
            .clone()
    }

    pub(crate) fn submit_shell(&self, id: String, command: String) -> Result<bool, ApiError> {
        let id = id.trim().to_string();
        if id.is_empty() {
            return Err(ApiError::bad_request("shell id must not be empty"));
        }
        if command.trim().is_empty() {
            return Err(ApiError::bad_request("shell command must not be empty"));
        }
        let mut seen = self.seen_shells.lock().expect("seen_shells lock poisoned");
        if let Some(existing) = self.shell_command(&id) {
            return duplicate_shell_result(&id, &existing, &command);
        }
        if let Some(existing) = seen.1.get(&id) {
            return duplicate_shell_result(&id, existing, &command);
        }
        seen.1.insert(id.clone(), command.clone());
        seen.0.push_back(id.clone());
        while seen.0.len() > MAX_SEEN_SUBMISSIONS {
            if let Some(evicted) = seen.0.pop_front() {
                seen.1.remove(&evicted);
            }
        }
        {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            if let Some(existing) = state.shells.iter().find(|shell| shell.id == id) {
                let existing = existing.command.clone();
                drop(state);
                return duplicate_shell_result(&id, &existing, &command);
            }
            state.pending_shells.insert(id.clone());
        }
        if let Err(error) = self.submit_command(SessionCommand::RunShell {
            id: id.clone(),
            command,
        }) {
            seen.1.remove(&id);
            seen.0.retain(|entry| entry != &id);
            self.state
                .write()
                .expect("bridge state lock poisoned")
                .pending_shells
                .remove(&id);
            return Err(error);
        }
        Ok(true)
    }

    pub(crate) fn cancel_shell(&self, id: String) -> Result<(), ApiError> {
        let id = id.trim().to_string();
        if id.is_empty() {
            return Err(ApiError::bad_request("shell id must not be empty"));
        }
        let state = self.state.read().expect("bridge state lock poisoned");
        let running = state.pending_shells.contains(&id)
            || state
                .shells
                .iter()
                .find(|shell| shell.id == id)
                .is_some_and(|shell| shell.status == ShellStatus::Running);
        drop(state);
        if !running {
            return Err(ApiError::not_found(format!(
                "shell request {id} is not running"
            )));
        }
        self.submit_command(SessionCommand::CancelShell { id })?;
        Ok(())
    }

    fn seen_shell_command(&self, id: &str) -> Option<String> {
        self.seen_shells
            .lock()
            .expect("seen_shells lock poisoned")
            .1
            .get(id)
            .cloned()
    }

    fn shell_command(&self, id: &str) -> Option<String> {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .shells
            .iter()
            .find(|shell| shell.id == id)
            .map(|shell| shell.command.clone())
    }

    pub(crate) fn cancel_task(
        &self,
        session_id: &str,
        kind: super::protocol::RunningTaskKind,
        id: &str,
    ) -> Result<(), ApiError> {
        use super::protocol::RunningTaskKind;
        let target = {
            let state = self.state.read().expect("bridge state lock poisoned");
            if state.session.id != session_id {
                return Err(ApiError::not_found("session is no longer active"));
            }
            state.tasks.stop_target(kind, id)?
        };
        let Some(target) = target else {
            return Ok(());
        };
        let outcome = match kind {
            RunningTaskKind::Subagent => match self.ingress.cancel_subagent_run(&target) {
                crate::subagent::SubagentCancelOutcome::Requested => StopOutcome::Requested,
                crate::subagent::SubagentCancelOutcome::AlreadyRequested => {
                    StopOutcome::AlreadyRequested
                }
                crate::subagent::SubagentCancelOutcome::Finished => StopOutcome::Finished,
                crate::subagent::SubagentCancelOutcome::Unknown => StopOutcome::Unknown,
            },
            RunningTaskKind::Shell => {
                if crate::tool::background::cancel_for_session(&target, session_id) {
                    StopOutcome::Requested
                } else {
                    StopOutcome::Finished
                }
            }
        };
        let changed = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            if state.session.id != session_id {
                return Err(ApiError::not_found("session is no longer active"));
            }
            state.tasks.apply_stop_outcome(kind, &target, outcome)
        };
        if changed {
            self.tasks_changed.notify_one();
        }
        Ok(())
    }

    pub(crate) fn interrupt(&self) -> Result<(), ApiError> {
        self.ingress
            .request_interrupt()
            .map_err(|error| ApiError::internal(error.to_string()))
    }

    pub(crate) fn respond_permission(
        &self,
        request_id: &str,
        decision: PermissionDecisionKind,
    ) -> Result<(), ApiError> {
        let entry = {
            let mut map = self
                .pending_permissions
                .lock()
                .expect("pending_permissions lock poisoned");
            let Some(entry) = map.remove(request_id) else {
                return Err(ApiError::conflict(
                    "permission request not found or already resolved",
                ));
            };
            entry
        };

        let response = match decision {
            PermissionDecisionKind::AllowOnce => PermissionResponse::AllowOnce,
            PermissionDecisionKind::AllowAlways if entry.view.can_allow_always => {
                PermissionResponse::AllowAlways
            }
            PermissionDecisionKind::AllowAlways => {
                self.pending_permissions
                    .lock()
                    .expect("pending_permissions lock poisoned")
                    .insert(request_id.to_string(), entry);
                return Err(ApiError::bad_request(
                    "allow_always is not available for this permission request",
                ));
            }
            PermissionDecisionKind::Deny => PermissionResponse::Deny,
        };

        entry
            .handle
            .respond(response)
            .map_err(|error| ApiError::conflict(error.to_string()))?;

        let decision_label = match response {
            PermissionResponse::AllowOnce => "allow_once",
            PermissionResponse::AllowAlways => "allow_always",
            PermissionResponse::Deny => "deny",
        };
        let envelope = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            state
                .pending_permissions
                .retain(|item| item.request_id != request_id);
            state.push_event(
                "permission_resolved",
                json!({
                    "request_id": request_id,
                    "call_id": entry.view.call_id,
                    "tool_name": entry.view.tool_name,
                    "decision": decision_label,
                }),
            )
        };
        let _ = self.broadcast_tx.send(envelope);
        self.notify_global_status();
        Ok(())
    }

    pub(crate) fn respond_question(
        &self,
        request_id: &str,
        answers: Option<Vec<Vec<String>>>,
        cancel_reason: Option<String>,
    ) -> Result<(), ApiError> {
        let entry = {
            let mut map = self
                .pending_questions
                .lock()
                .expect("pending_questions lock poisoned");
            let Some(entry) = map.remove(request_id) else {
                return Err(ApiError::conflict(
                    "question request not found or already resolved",
                ));
            };
            entry
        };

        let action_label = if let Some(answers) = answers {
            if let Err(error) =
                crate::tool::validate_question_answers(&entry.view.questions, &answers)
            {
                self.pending_questions
                    .lock()
                    .expect("pending_questions lock poisoned")
                    .insert(request_id.to_string(), entry);
                return Err(ApiError::bad_request(error.to_string()));
            }
            entry
                .handle
                .answer(QuestionResponse { answers })
                .map_err(|error| ApiError::conflict(error.to_string()))?;
            "answered"
        } else {
            let reason = cancel_reason
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "question cancelled by user".to_string());
            entry
                .handle
                .cancel(reason)
                .map_err(|error| ApiError::conflict(error.to_string()))?;
            "cancelled"
        };

        let envelope = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            state
                .pending_questions
                .retain(|item| item.request_id != request_id);
            state.push_event(
                "question_resolved",
                json!({
                    "request_id": request_id,
                    "action": action_label,
                }),
            )
        };
        let _ = self.broadcast_tx.send(envelope);
        self.notify_global_status();
        Ok(())
    }

    pub(crate) fn ensure_idle(&self) -> Result<(), ApiError> {
        let status = self
            .state
            .read()
            .expect("bridge state lock poisoned")
            .session
            .status;
        if status != SessionRunStatus::Idle {
            return Err(ApiError::conflict(
                "operation is not available while a turn or compaction is running",
            ));
        }
        Ok(())
    }

    pub(crate) fn new_session(&self) -> Result<(), ApiError> {
        self.ensure_idle()?;
        self.submit_command(SessionCommand::NewSession)
    }

    pub(crate) fn resume_session(&self, session_id: String) -> Result<(), ApiError> {
        self.ensure_idle()?;
        let session_id = session_id.trim().to_string();
        if session_id.is_empty() {
            return Err(ApiError::bad_request("session_id must not be empty"));
        }
        self.submit_command(SessionCommand::ResumeSession(session_id))
    }

    pub(crate) fn rename_session(&self, session_id: &str, title: String) -> Result<(), ApiError> {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err(ApiError::bad_request("title must not be empty"));
        }
        let current = self.current_session_id();
        if session_id != "current" && session_id != current {
            return Err(ApiError::conflict(
                "only the active session can be renamed right now",
            ));
        }
        self.submit_command(SessionCommand::RenameSession(title))
    }

    pub(crate) fn navigate_history(
        &self,
        session_id: &str,
        target_entry_id: String,
    ) -> Result<(), ApiError> {
        self.ensure_idle()?;
        let target_entry_id = target_entry_id.trim().to_string();
        if target_entry_id.is_empty() {
            return Err(ApiError::bad_request("target_entry_id must not be empty"));
        }
        let current = self.current_session_id();
        if session_id != "current" && session_id != current {
            return Err(ApiError::conflict("the active session has changed"));
        }
        self.submit_command(SessionCommand::NavigateHistory { target_entry_id })
    }

    pub(crate) async fn select_history_entry(
        &self,
        session_id: String,
        entry_id: String,
    ) -> Result<Option<UserMessageContent>, ApiError> {
        self.ensure_idle()?;
        self.ingress
            .select_history_entry(session_id, entry_id)
            .await
            .map_err(|error| ApiError::conflict(error.to_string()))
    }

    pub(crate) fn undo(&self) -> Result<(), ApiError> {
        self.ensure_idle()?;
        self.submit_command(SessionCommand::Undo)
    }

    pub(crate) fn redo(&self) -> Result<(), ApiError> {
        self.ensure_idle()?;
        self.submit_command(SessionCommand::Redo)
    }

    pub(crate) fn compact(&self) -> Result<(), ApiError> {
        self.ensure_idle()?;
        self.submit_command(SessionCommand::Compact)
    }

    pub(crate) fn update_settings(&self, request: UpdateSettingsRequest) -> Result<(), ApiError> {
        let mut commands = Vec::new();
        if let Some(model_id) = request.model_id {
            let model_id = model_id.trim().to_string();
            if model_id.is_empty() {
                return Err(ApiError::bad_request("model_id must not be empty"));
            }
            commands.push(SessionCommand::SetModel(model_id));
        }
        if let Some(effort_raw) = request.reasoning_effort {
            let effort = parse_reasoning_effort(&effort_raw).ok_or_else(|| {
                ApiError::bad_request(format!("unknown reasoning_effort: {effort_raw}"))
            })?;
            commands.push(SessionCommand::SetReasoningEffort(effort));
        }
        if let Some(mode_raw) = request.permission_mode {
            let mode = PermissionMode::parse(&mode_raw).ok_or_else(|| {
                ApiError::bad_request(format!("unknown permission_mode: {mode_raw}"))
            })?;
            commands.push(SessionCommand::SetPermissionMode(mode));
        }
        if let Some(fast_opt) = request.fast_mode {
            let tier = match fast_opt.as_deref().map(str::trim) {
                None | Some("") | Some("off") => None,
                Some(other) => Some(FastModeTier::parse(other).ok_or_else(|| {
                    ApiError::bad_request(format!("unknown fast_mode tier: {other}"))
                })?),
            };
            commands.push(SessionCommand::SetFastMode(tier));
        }
        if let Some(fake_opt) = request.fake_client {
            let client = match fake_opt.as_deref().map(str::trim) {
                None | Some("") | Some("off") => None,
                Some(other) => Some(FakeClient::parse(other).ok_or_else(|| {
                    ApiError::bad_request(format!("unknown fake_client: {other}"))
                })?),
            };
            commands.push(SessionCommand::SetFakeClient(client));
        }
        if let Some(server_name) = request.toggle_mcp_server {
            let server_name = server_name.trim().to_string();
            if server_name.is_empty() {
                return Err(ApiError::bad_request("toggle_mcp_server must not be empty"));
            }
            commands.push(SessionCommand::ToggleMcpServer(server_name));
        }
        if commands.is_empty() {
            return Err(ApiError::bad_request("no settings fields provided"));
        }
        for command in commands {
            self.submit_command(command)?;
        }
        Ok(())
    }

    pub(crate) fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub(crate) fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.pending_permissions
            .lock()
            .expect("pending_permissions lock poisoned")
            .clear();
        self.pending_questions
            .lock()
            .expect("pending_questions lock poisoned")
            .clear();
        let _ = self.ingress.shutdown();
    }

    pub(crate) async fn join(&self) {
        let handle = self.task.lock().expect("bridge task lock poisoned").take();
        if let Some(handle) = handle {
            let _ = handle.await;
        }
    }

    fn submit_command(&self, command: SessionCommand) -> Result<(), ApiError> {
        self.ingress
            .submit(command)
            .map_err(|error| ApiError::internal(error.to_string()))
    }

    async fn run_event_loop(
        self: Arc<Self>,
        mut event_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
    ) {
        let mut coalescer = DeltaCoalescer::default();
        let mut flush_timer: Option<std::pin::Pin<Box<Sleep>>> = None;
        let mut shutdown_rx = self.subscribe_shutdown();

        loop {
            tokio::select! {
                _ = async {
                    let _ = shutdown_rx.wait_for(|&stopped| stopped).await;
                } => {
                    self.flush_coalesced(&mut coalescer);
                    break;
                }
                _ = self.tasks_changed.notified() => {
                    self.flush_coalesced(&mut coalescer);
                    flush_timer = None;
                    self.broadcast_tasks_snapshot();
                }
                maybe_event = event_rx.recv() => {
                    let Some(event) = maybe_event else {
                        self.flush_coalesced(&mut coalescer);
                        break;
                    };
                    match event {
                        SessionTransportEvent::AssistantDelta(ev) => {
                            if ev.delta.is_empty() {
                                continue;
                            }
                            if !coalescer.can_merge_assistant(&ev.message_id) {
                                self.flush_coalesced(&mut coalescer);
                            }
                            coalescer.push_assistant(ev.message_id, &ev.delta);
                            if flush_timer.is_none() {
                                flush_timer = Some(Box::pin(tokio::time::sleep_until(
                                    Instant::now() + COALESCE_WINDOW,
                                )));
                            }
                        }
                        SessionTransportEvent::ReasoningDelta(ev) => {
                            if ev.delta.is_empty() {
                                continue;
                            }
                            if !coalescer.can_merge_reasoning(&ev.item_id) {
                                self.flush_coalesced(&mut coalescer);
                            }
                            coalescer.push_reasoning(ev.item_id, &ev.delta);
                            if flush_timer.is_none() {
                                flush_timer = Some(Box::pin(tokio::time::sleep_until(
                                    Instant::now() + COALESCE_WINDOW,
                                )));
                            }
                        }
                        SessionTransportEvent::ToolOutputDelta(ev) => {
                            let stream_name = match ev.stream {
                                crate::tool::ToolOutputStream::Stdout => "stdout",
                                crate::tool::ToolOutputStream::Stderr => "stderr",
                            };
                            if !coalescer.can_merge_tool_output(&ev.call_id, stream_name) {
                                self.flush_coalesced(&mut coalescer);
                            }
                            coalescer.push_tool_output(ev.call_id, stream_name, &ev.chunk);
                            if flush_timer.is_none() {
                                flush_timer = Some(Box::pin(tokio::time::sleep_until(
                                    Instant::now() + COALESCE_WINDOW,
                                )));
                            }
                        }
                        other => {
                            self.flush_coalesced(&mut coalescer);
                            flush_timer = None;
                            self.handle_event(other);
                        }
                    }
                }
                _ = async {
                    if let Some(timer) = flush_timer.as_mut() {
                        timer.as_mut().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    self.flush_coalesced(&mut coalescer);
                    flush_timer = None;
                }
            }
        }
    }

    fn flush_coalesced(&self, coalescer: &mut DeltaCoalescer) {
        let Some(batch) = coalescer.take() else {
            return;
        };
        let envelope = match batch {
            CoalescedBatch::Assistant { message_id, delta } => {
                let mut state = self.state.write().expect("bridge state lock poisoned");
                let event_seq = Some(state.latest_seq + 1);
                let active = state
                    .active_turn
                    .get_or_insert_with(ActiveTurnView::default);
                push_assistant_delta(active, message_id.as_deref(), &delta, event_seq);
                state.push_event(
                    "assistant_delta",
                    json!({ "message_id": message_id, "delta": delta }),
                )
            }
            CoalescedBatch::Reasoning { item_id, delta } => {
                let mut state = self.state.write().expect("bridge state lock poisoned");
                let event_seq = Some(state.latest_seq + 1);
                let active = state
                    .active_turn
                    .get_or_insert_with(ActiveTurnView::default);
                let item_id_opt = (!item_id.is_empty()).then_some(item_id.as_str());
                push_reasoning_delta(active, item_id_opt, &delta, event_seq);
                state.push_event(
                    "reasoning_delta",
                    json!({ "item_id": item_id, "delta": delta }),
                )
            }
            CoalescedBatch::ToolOutput {
                call_id,
                stream,
                chunk,
            } => {
                let mut state = self.state.write().expect("bridge state lock poisoned");
                let chunk = crate::redact::restore_session_text(&state.session.id, &chunk);
                if let Some(active) = state.active_turn.as_mut()
                    && let Some(tool) = find_active_tool_mut(active, &call_id)
                    && tool.output.len() < MAX_TOOL_OUTPUT_SNAPSHOT_BYTES
                {
                    let remain = MAX_TOOL_OUTPUT_SNAPSHOT_BYTES - tool.output.len();
                    let append = truncate_utf8(&chunk, remain);
                    tool.output.push_str(append);
                }
                state.push_event(
                    "tool_output_delta",
                    json!({ "call_id": call_id, "stream": stream, "chunk": chunk }),
                )
            }
        };
        let _ = self.broadcast_tx.send(envelope);
    }

    fn handle_event(self: &Arc<Self>, event: SessionTransportEvent) {
        let tasks_changed = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            let session_id = state.session.id.clone();
            state.tasks.apply(&event, &session_id)
        };
        match event {
            SessionTransportEvent::TurnStarted => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.session.status = SessionRunStatus::Running;
                    state.active_turn = Some(ActiveTurnView::default());
                    state.push_event("turn_started", json!({}))
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::UserMessage(ev) => {
                let attachments = ev
                    .content
                    .attachments
                    .iter()
                    .map(|att| json!({ "id": att.id, "label": att.label, "mime": att.mime }))
                    .collect::<Vec<_>>();
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state
                        .queued_prompts
                        .retain(|item| item.submission_id != ev.submission_id);
                    let projected = state.projected_user_submissions.remove(&ev.submission_id);
                    if projected && ev.message_id.is_none() {
                        None
                    } else {
                        Some(state.push_event(
                            "user_message",
                            json!({
                                "message_id": ev.message_id,
                                "submission_id": ev.submission_id,
                                "text": ev.content.text,
                                "attachments": attachments,
                                "queued": ev.queued,
                            }),
                        ))
                    }
                };
                if let Some(envelope) = envelope {
                    let _ = self.broadcast_tx.send(envelope);
                }
            }
            SessionTransportEvent::UserShellStarted {
                id,
                session_id,
                command,
                sequence,
            } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.pending_shells.remove(&id);
                    let event_seq = Some(state.latest_seq + 1);
                    if let Some(shell) = state.shells.iter_mut().find(|shell| shell.id == id) {
                        shell.command = command.clone();
                        shell.sequence.get_or_insert(sequence);
                        shell.event_seq = shell.event_seq.or(event_seq);
                        shell.status = ShellStatus::Running;
                        shell.error = None;
                    } else {
                        state.shells.push(ShellView {
                            id: id.clone(),
                            session_id: session_id.clone(),
                            command: command.clone(),
                            sequence: Some(sequence),
                            event_seq,
                            status: ShellStatus::Running,
                            stdout: String::new(),
                            stderr: String::new(),
                            stdout_truncated: false,
                            stderr_truncated: false,
                            exit_code: None,
                            cancelled: false,
                            error: None,
                        });
                    }
                    state.push_event(
                        "user_shell_started",
                        json!({
                            "id": id,
                            "session_id": session_id,
                            "command": command,
                            "sequence": sequence,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::UserShellOutput {
                id,
                session_id,
                stream,
                chunk,
            } => {
                let stream_name = match stream {
                    crate::tool::ToolOutputStream::Stdout => "stdout",
                    crate::tool::ToolOutputStream::Stderr => "stderr",
                };
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if let Some(shell) = state.shells.iter_mut().find(|shell| shell.id == id) {
                        let output = match stream {
                            crate::tool::ToolOutputStream::Stdout => &mut shell.stdout,
                            crate::tool::ToolOutputStream::Stderr => &mut shell.stderr,
                        };
                        if output.len() < MAX_TOOL_OUTPUT_SNAPSHOT_BYTES {
                            let remain = MAX_TOOL_OUTPUT_SNAPSHOT_BYTES - output.len();
                            output.push_str(truncate_utf8(&chunk, remain));
                        }
                    }
                    state.push_event(
                        "user_shell_output",
                        json!({
                            "id": id,
                            "session_id": session_id,
                            "stream": stream_name,
                            "chunk": chunk,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::UserShellFinished {
                id,
                session_id,
                result,
            } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.pending_shells.remove(&id);
                    let event_seq = Some(state.latest_seq + 1);
                    let (
                        status,
                        stdout,
                        stderr,
                        stdout_truncated,
                        stderr_truncated,
                        exit_code,
                        cancelled,
                        error,
                    ) = match &result {
                        Ok(shell) => (
                            if shell.cancelled {
                                ShellStatus::Cancelled
                            } else {
                                ShellStatus::Finished
                            },
                            shell.stdout.text.clone(),
                            shell.stderr.text.clone(),
                            shell.stdout.truncated,
                            shell.stderr.truncated,
                            shell.exit_code,
                            shell.cancelled,
                            None,
                        ),
                        Err(message) => (
                            ShellStatus::Error,
                            String::new(),
                            String::new(),
                            false,
                            false,
                            None,
                            false,
                            Some(message.clone()),
                        ),
                    };
                    if let Some(shell) = state.shells.iter_mut().find(|shell| shell.id == id) {
                        shell.status = status;
                        shell.stdout = stdout.clone();
                        shell.stderr = stderr.clone();
                        shell.stdout_truncated = stdout_truncated;
                        shell.stderr_truncated = stderr_truncated;
                        shell.exit_code = exit_code;
                        shell.cancelled = cancelled;
                        shell.error = error.clone();
                    } else {
                        state.shells.push(ShellView {
                            id: id.clone(),
                            session_id: session_id.clone(),
                            command: String::new(),
                            sequence: None,
                            event_seq,
                            status,
                            stdout: stdout.clone(),
                            stderr: stderr.clone(),
                            stdout_truncated,
                            stderr_truncated,
                            exit_code,
                            cancelled,
                            error: error.clone(),
                        });
                    }
                    state.push_event(
                        "user_shell_finished",
                        json!({
                            "id": id,
                            "session_id": session_id,
                            "status": status,
                            "stdout": stdout,
                            "stderr": stderr,
                            "stdout_truncated": stdout_truncated,
                            "stderr_truncated": stderr_truncated,
                            "exit_code": exit_code,
                            "cancelled": cancelled,
                            "error": error,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ReasoningDone(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let event_seq = Some(state.latest_seq + 1);
                    let active = state
                        .active_turn
                        .get_or_insert_with(ActiveTurnView::default);
                    let item_id_opt = (!ev.item_id.is_empty()).then_some(ev.item_id.as_str());
                    finish_reasoning(active, item_id_opt, &ev.text, event_seq);
                    state.push_event(
                        "reasoning_done",
                        json!({ "item_id": ev.item_id, "text": ev.text }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::AssistantPersisted { sequence } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let message_id = format!("seq-{sequence}");
                    if let Some(step) = state
                        .active_turn
                        .as_mut()
                        .and_then(|turn| turn.steps.last_mut())
                    {
                        step.message_id = Some(message_id.clone());
                    }
                    state.push_event("assistant_persisted", json!({ "message_id": message_id }))
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::AssistantDone { message_id } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if let Some(active) = state.active_turn.as_mut()
                        && let Some(id) = message_id.as_ref()
                        && let Some(step) = active.steps.last_mut()
                    {
                        step.message_id = Some(id.clone());
                    }
                    state.push_event("assistant_done", json!({ "message_id": message_id }))
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ToolPending(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let event_seq = Some(state.latest_seq + 1);
                    let active = state
                        .active_turn
                        .get_or_insert_with(ActiveTurnView::default);
                    if find_active_tool_mut(active, &ev.call_id).is_none() {
                        if active
                            .steps
                            .last()
                            .and_then(|step| step.message_id.as_deref())
                            .is_some_and(|id| id.starts_with("seq-"))
                        {
                            active.steps.push(ActiveTurnStepView {
                                event_seq,
                                ..Default::default()
                            });
                        }
                        let step = current_step_for_tool_mut(active, event_seq);
                        step.tools.push(ActiveToolView {
                            call_id: ev.call_id.clone(),
                            name: ev.name.clone(),
                            summary: ev.name.clone(),
                            arguments: None,
                            status: "pending".to_string(),
                            output: String::new(),
                        });
                    }
                    state.push_event(
                        "tool_pending",
                        json!({ "call_id": ev.call_id, "name": ev.name }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ToolStarted(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let session_id = state.session.id.clone();
                    let summary = crate::redact::restore_session_text(&session_id, &ev.summary);
                    let arguments = ev
                        .arguments
                        .as_deref()
                        .map(|raw| crate::redact::restore_session_text(&session_id, raw));
                    let event_seq = Some(state.latest_seq + 1);
                    let active = state
                        .active_turn
                        .get_or_insert_with(ActiveTurnView::default);
                    if let Some(tool) = find_active_tool_mut(active, &ev.call_id) {
                        tool.name = ev.name.clone();
                        tool.summary = summary.clone();
                        tool.arguments = arguments.clone();
                        tool.status = "running".to_string();
                    } else {
                        let step = current_step_for_tool_mut(active, event_seq);
                        step.tools.push(ActiveToolView {
                            call_id: ev.call_id.clone(),
                            name: ev.name.clone(),
                            summary: summary.clone(),
                            arguments: arguments.clone(),
                            status: "running".to_string(),
                            output: String::new(),
                        });
                    }
                    state.push_event(
                        "tool_started",
                        json!({
                            "call_id": ev.call_id,
                            "name": ev.name,
                            "summary": summary,
                            "arguments": arguments,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ToolFinished(ev) => {
                let outcome = match ev.outcome {
                    ToolOutcome::Success => "success",
                    ToolOutcome::Failure => "failure",
                };
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let session_id = state.session.id.clone();
                    let summary = crate::redact::restore_session_text(&session_id, &ev.summary);
                    let output = ev
                        .output
                        .as_deref()
                        .map(|raw| crate::redact::restore_session_text(&session_id, raw));
                    if let Some(active) = state.active_turn.as_mut()
                        && let Some(tool) = find_active_tool_mut(active, &ev.call_id)
                    {
                        tool.summary = summary.clone();
                        tool.status = outcome.to_string();
                        if let Some(output) = &output
                            && tool.output.is_empty()
                        {
                            tool.output =
                                truncate_utf8(output, MAX_TOOL_OUTPUT_SNAPSHOT_BYTES).to_string();
                        }
                    }
                    state.push_event(
                        "tool_finished",
                        json!({
                            "call_id": ev.call_id,
                            "name": ev.name,
                            "summary": summary,
                            "outcome": outcome,
                            "output": output,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ToolCancelled(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if let Some(active) = state.active_turn.as_mut()
                        && let Some(tool) = find_active_tool_mut(active, &ev.call_id)
                    {
                        tool.status = "cancelled".to_string();
                    }
                    state.push_event(
                        "tool_cancelled",
                        json!({ "call_id": ev.call_id, "name": ev.name }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::QueuedPromptAccepted { prompt } => {
                let attachments = prompt
                    .content
                    .attachments
                    .iter()
                    .map(|att| json!({ "id": att.id, "label": att.label, "mime": att.mime }))
                    .collect::<Vec<_>>();
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let was_queued = state
                        .queued_prompts
                        .iter()
                        .any(|item| item.submission_id == prompt.id);
                    if was_queued {
                        state
                            .queued_prompts
                            .retain(|item| item.submission_id != prompt.id);
                        state.projected_user_submissions.insert(prompt.id.clone());
                        Some(state.push_event(
                            "user_message",
                            json!({
                                "message_id": Value::Null,
                                "submission_id": prompt.id,
                                "text": prompt.content.text,
                                "attachments": attachments,
                                "queued": false,
                            }),
                        ))
                    } else {
                        None
                    }
                };
                if let Some(envelope) = envelope {
                    let _ = self.broadcast_tx.send(envelope);
                }
            }
            SessionTransportEvent::PromptCancelled { submission_id } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state
                        .queued_prompts
                        .retain(|item| item.submission_id != submission_id);
                    state.push_event(
                        "prompt_cancelled",
                        json!({ "submission_id": submission_id }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::PermissionRequested { event, handle } => {
                self.register_permission(event, handle, None, None);
            }
            SessionTransportEvent::ChildPermissionRequested {
                child_session_id,
                agent_name,
                event,
                handle,
                ..
            } => {
                self.register_permission(event, handle, Some(child_session_id), agent_name);
            }
            SessionTransportEvent::QuestionRequested { request, handle } => {
                self.register_question(request, handle, None);
            }
            SessionTransportEvent::ChildQuestionRequested {
                child_session_id,
                request,
                handle,
            } => {
                self.register_question(request, handle, Some(child_session_id));
            }
            SessionTransportEvent::PermissionResolved(ev) => {
                let removed_id = {
                    let mut map = self
                        .pending_permissions
                        .lock()
                        .expect("pending_permissions lock poisoned");
                    let key = map
                        .iter()
                        .find(|(_, entry)| entry.view.call_id == ev.call_id)
                        .map(|(k, _)| k.clone());
                    if let Some(key) = &key {
                        map.remove(key);
                    }
                    key
                };
                if let Some(request_id) = removed_id {
                    let envelope = {
                        let mut state = self.state.write().expect("bridge state lock poisoned");
                        state
                            .pending_permissions
                            .retain(|item| item.request_id != request_id);
                        state.push_event(
                            "permission_resolved",
                            json!({
                                "request_id": request_id,
                                "call_id": ev.call_id,
                                "tool_name": ev.tool_name,
                                "decision": format!("{:?}", ev.decision).to_ascii_lowercase(),
                            }),
                        )
                    };
                    let _ = self.broadcast_tx.send(envelope);
                    self.notify_global_status();
                }
            }
            SessionTransportEvent::TodoSnapshot(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let session_id = state.session.id.clone();
                    let items = ev
                        .items
                        .into_iter()
                        .map(|item| TodoItemView {
                            id: item.id,
                            content: crate::redact::restore_session_text(
                                &session_id,
                                &item.content,
                            ),
                            status: todo_status_str(item.status).to_string(),
                        })
                        .collect::<Vec<_>>();
                    state.todos = items.clone();
                    state.push_event("todo_snapshot", json!({ "items": items }))
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::PreparedTokenUsage(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let mut view = state.token_usage.clone().unwrap_or(TokenUsageView {
                        used_tokens: ev.used_tokens,
                        context_window_tokens: ev.context_window_tokens,
                        input_tokens: ev.input_tokens,
                        output_tokens: ev.output_tokens,
                        cached_tokens: ev.cached_tokens,
                        prompt_composition: Vec::new(),
                    });
                    view.prompt_composition = prompt_composition_views(&ev.prompt_composition);
                    state.token_usage = Some(view.clone());
                    state.push_event("token_usage", serde_json::to_value(&view).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::TokenUsage(ev)
            | SessionTransportEvent::SessionTokenUsage(ev) => {
                let previous_composition = {
                    let state = self.state.read().expect("bridge state lock poisoned");
                    state
                        .token_usage
                        .as_ref()
                        .map(|usage| usage.prompt_composition.clone())
                        .unwrap_or_default()
                };
                let prompt_composition = if ev.prompt_composition.is_empty() {
                    previous_composition
                } else {
                    prompt_composition_views(&ev.prompt_composition)
                };
                let view = TokenUsageView {
                    used_tokens: ev.used_tokens,
                    context_window_tokens: ev.context_window_tokens,
                    input_tokens: ev.input_tokens,
                    output_tokens: ev.output_tokens,
                    cached_tokens: ev.cached_tokens,
                    prompt_composition,
                };
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.token_usage = Some(view.clone());
                    state.push_event("token_usage", serde_json::to_value(&view).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::RetryScheduled(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "retry_lifecycle",
                        json!({
                            "phase": "scheduled",
                            "attempt": ev.attempt,
                            "max_attempts": ev.max_attempts,
                            "delay_secs": ev.delay_secs,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::RetryStarted(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "retry_lifecycle",
                        json!({
                            "phase": "started",
                            "attempt": ev.attempt,
                            "max_attempts": ev.max_attempts,
                            "delay_secs": ev.delay_secs,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ManualCompactionStarted
            | SessionTransportEvent::CompactionStarted => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.session.status = SessionRunStatus::Compacting;
                    state.push_event("compaction_state", json!({ "phase": "started" }))
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::CompactionPreviewDelta { delta } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "compaction_state",
                        json!({ "phase": "preview_delta", "delta": delta }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::CompactionCommitted { summary } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let summary = summary
                        .as_deref()
                        .map(|text| crate::redact::restore_session_text(&state.session.id, text));
                    if state.session.status == SessionRunStatus::Compacting {
                        state.session.status = SessionRunStatus::Idle;
                    }
                    state.push_event(
                        "compaction_state",
                        json!({ "phase": "committed", "summary": summary }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::CompactionNoProgress { blockers } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if state.session.status == SessionRunStatus::Compacting {
                        state.session.status = SessionRunStatus::Idle;
                    }
                    state.push_event(
                        "compaction_state",
                        json!({ "phase": "no_progress", "blockers": blockers }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::CompactionFailed => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if state.session.status == SessionRunStatus::Compacting {
                        state.session.status = SessionRunStatus::Idle;
                    }
                    state.push_event("compaction_state", json!({ "phase": "failed" }))
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::CompactionCancelled => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if state.session.status == SessionRunStatus::Compacting {
                        state.session.status = SessionRunStatus::Idle;
                    }
                    state.push_event("compaction_state", json!({ "phase": "cancelled" }))
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::ModelChanged { model_id } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.model_id = model_id.clone();
                    if let Some(found) = state.settings.models.iter().find(|m| m.id == model_id) {
                        state.settings.model_label = found.label.clone();
                    } else {
                        state.settings.model_label = model_id;
                    }
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::PermissionModeChanged { mode } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.permission_mode = mode;
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ReasoningEffortChanged { effort } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.reasoning_effort = Some(effort.as_str().to_string());
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::FastModeChanged { enabled } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if !enabled {
                        state.settings.fast_mode = None;
                    } else if state.settings.fast_mode.is_none() {
                        state.settings.fast_mode = Some("fast".to_string());
                    }
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::FastModeTierChanged { tier } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.fast_mode = tier.map(|t| t.as_str().to_string());
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::FakeClientChanged { client } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.fake_client = client.map(|c| c.as_str().to_string());
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::RedactionChanged { enabled } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.redact_enabled = enabled;
                    state.settings.redact_status = current_redact_status(enabled);
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::McpToolsDiscovered(entries) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let existing_tools: HashMap<String, Vec<McpToolView>> = state
                        .settings
                        .mcp_servers
                        .drain(..)
                        .map(|s| (s.name, s.tools))
                        .collect();
                    state.settings.mcp_servers = entries
                        .into_iter()
                        .map(|entry| {
                            let is_online = matches!(entry.status, McpServerStatus::Online { .. });
                            let tools = if is_online {
                                existing_tools.get(&entry.name).cloned().unwrap_or_default()
                            } else {
                                Vec::new()
                            };
                            mcp_server_view(entry, false, tools)
                        })
                        .collect();
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::McpServerUpdated(entry) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let is_online = matches!(entry.status, McpServerStatus::Online { .. });
                    if let Some(existing) = state
                        .settings
                        .mcp_servers
                        .iter_mut()
                        .find(|s| s.name == entry.name)
                    {
                        let tools = if is_online {
                            std::mem::take(&mut existing.tools)
                        } else {
                            Vec::new()
                        };
                        *existing = mcp_server_view(entry, false, tools);
                    } else {
                        state
                            .settings
                            .mcp_servers
                            .push(mcp_server_view(entry, false, Vec::new()));
                    }
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::McpServerToolsUpdated { name, tools } => {
                let tool_views: Vec<McpToolView> = tools
                    .into_iter()
                    .map(|tool| McpToolView {
                        name: tool.name,
                        description: tool.description,
                    })
                    .collect();
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if let Some(existing) = state
                        .settings
                        .mcp_servers
                        .iter_mut()
                        .find(|s| s.name == name)
                    {
                        existing.tools = tool_views;
                    } else {
                        state.settings.mcp_servers.push(McpServerView {
                            name,
                            enabled: true,
                            status: "online".to_string(),
                            tool_count: tool_views.len(),
                            error: None,
                            updating: false,
                            tools: tool_views,
                        });
                    }
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::McpServerUpdating { name, updating } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if let Some(existing) = state
                        .settings
                        .mcp_servers
                        .iter_mut()
                        .find(|s| s.name == name)
                    {
                        existing.updating = updating;
                    }
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ModelCatalogUpdated(ev) => {
                let models = ev
                    .models
                    .into_iter()
                    .map(|entry| ModelOptionView {
                        id: entry.id,
                        label: entry.label,
                        context_window_tokens: entry.context_window_tokens,
                        supports_input_images: entry.supports_input_images,
                        supports_input_pdf: entry.supports_input_pdf,
                        default_reasoning_effort: entry.reasoning.effort,
                        reasoning_efforts: entry.reasoning.efforts,
                    })
                    .collect::<Vec<_>>();
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.settings.models = models;
                    let settings = state.settings.clone();
                    state.push_event("settings_changed", serde_json::to_value(&settings).unwrap())
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::SessionStarted { session_id, .. } => {
                self.clear_pending_interactions();
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.session = SessionMetaView {
                        id: session_id.clone(),
                        title: None,
                        status: SessionRunStatus::Idle,
                    };
                    state.active_turn = None;
                    state.child_turns.clear();
                    state.queued_prompts.clear();
                    state.shells.clear();
                    state.pending_shells.clear();
                    state.projected_user_submissions.clear();
                    state.todos.clear();
                    state.token_usage = None;
                    state.pending_permissions.clear();
                    state.pending_questions.clear();
                    state.push_event(
                        "session_switched",
                        json!({ "session_id": session_id, "kind": "new" }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::SessionResumed {
                source,
                session_id,
                branch_id,
                records,
                model_id,
                token_usage,
                ..
            } => {
                let loaded = matches!(source, crate::session::SessionResumeSource::Loaded);
                if loaded {
                    self.clear_pending_interactions();
                }
                let restored_title = records.iter().rev().find_map(|record| match &record.event {
                    crate::event_store::TranscriptEvent::SessionTitle { title } => {
                        let restored = crate::redact::restore_session_text(&session_id, title);
                        let trimmed = restored.trim();
                        (!trimmed.is_empty()).then(|| trimmed.to_string())
                    }
                    _ => None,
                });
                let restored_todos = restore_latest_todo_snapshot(&records)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|item| TodoItemView {
                        id: item.id,
                        content: crate::redact::restore_session_text(&session_id, &item.content),
                        status: todo_status_str(item.status).to_string(),
                    })
                    .collect();
                let mut history_records = records;
                super::routes::restore_transcript_records(&mut history_records);
                let mut messages = super::routes::project_history_messages(&history_records);
                let projected_shells = super::routes::project_shell_views(&history_records);
                let start = messages
                    .len()
                    .saturating_sub(super::routes::DEFAULT_MESSAGES_LIMIT);
                let messages = messages.split_off(start);
                let next_before = (start > 0).then_some(start);
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.context_branch = (!branch_id.trim().is_empty()).then_some(branch_id);
                    state.todos = restored_todos;
                    state.session = SessionMetaView {
                        id: session_id.clone(),
                        title: restored_title,
                        status: SessionRunStatus::Idle,
                    };
                    if let Some(model_id) = model_id {
                        state.settings.model_id = model_id.clone();
                        state.settings.model_label = state
                            .settings
                            .models
                            .iter()
                            .find(|m| m.id == model_id)
                            .map(|m| m.label.clone())
                            .unwrap_or(model_id);
                    }
                    state.token_usage = token_usage.map(|u| TokenUsageView {
                        used_tokens: u.used_tokens,
                        context_window_tokens: u.context_window_tokens,
                        input_tokens: u.input_tokens,
                        output_tokens: u.output_tokens,
                        cached_tokens: u.cached_tokens,
                        prompt_composition: prompt_composition_views(&u.prompt_composition),
                    });
                    state.active_turn = None;
                    if loaded {
                        state.child_turns.clear();
                        state.queued_prompts.clear();
                        state.pending_shells.clear();
                        state.projected_user_submissions.clear();
                        state.pending_permissions.clear();
                        state.pending_questions.clear();
                    }
                    let live_shells = state
                        .shells
                        .iter()
                        .filter(|shell| !loaded && shell.status == ShellStatus::Running)
                        .cloned()
                        .collect::<Vec<_>>();
                    state.shells = projected_shells;
                    for live in live_shells {
                        if let Some(existing) =
                            state.shells.iter_mut().find(|shell| shell.id == live.id)
                        {
                            *existing = live;
                        } else {
                            state.shells.push(live);
                        }
                    }
                    let mut snapshot = state.snapshot();
                    snapshot.latest_seq = state.latest_seq + 1;
                    state.push_event(
                        "session_switched",
                        json!({
                            "session_id": session_id,
                            "kind": "resumed",
                            "snapshot": snapshot,
                            "messages": messages,
                            "next_before": next_before,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::SessionTitleUpdated { session_id, title } => {
                let title = crate::redact::restore_session_text(&session_id, &title);
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    if state.session.id == session_id {
                        state.session.title = Some(title.clone());
                    }
                    state.push_event(
                        "session_title_updated",
                        json!({ "session_id": session_id, "title": title }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
            }
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name,
                parent_tool_call_id,
                event,
            } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let parent_session_id = state.session.id.clone();
                    let restore = |text: &str| {
                        let first = crate::redact::restore_session_text(&child_session_id, text);
                        crate::redact::restore_session_text(&parent_session_id, &first)
                    };
                    let entry = state
                        .child_turns
                        .entry(child_session_id.clone())
                        .or_insert_with(|| ChildLiveState {
                            agent_name: agent_name
                                .clone()
                                .unwrap_or_else(|| "subagent".to_string()),
                            status: "running".to_string(),
                            active_turn: None,
                            updated_at_ms: now_unix_ms(),
                        });
                    if let Some(name) = agent_name.as_ref().filter(|n| !n.trim().is_empty()) {
                        entry.agent_name = name.clone();
                    }
                    entry.updated_at_ms = now_unix_ms();
                    let mut notify = false;
                    match event {
                        SessionEvent::TurnStarted => {
                            entry.status = "running".to_string();
                            entry.active_turn = Some(ActiveTurnView::default());
                            notify = true;
                        }
                        SessionEvent::AssistantDelta(ev) => {
                            let active = entry
                                .active_turn
                                .get_or_insert_with(ActiveTurnView::default);
                            push_assistant_delta(active, ev.message_id.as_deref(), &ev.delta, None);
                        }
                        SessionEvent::ReasoningDelta(ev) => {
                            let active = entry
                                .active_turn
                                .get_or_insert_with(ActiveTurnView::default);
                            let item_id = (!ev.item_id.is_empty()).then_some(ev.item_id.as_str());
                            push_reasoning_delta(active, item_id, &ev.delta, None);
                        }
                        SessionEvent::ReasoningDone(ev) => {
                            let active = entry
                                .active_turn
                                .get_or_insert_with(ActiveTurnView::default);
                            let item_id = (!ev.item_id.is_empty()).then_some(ev.item_id.as_str());
                            finish_reasoning(active, item_id, &restore(&ev.text), None);
                            notify = true;
                        }
                        SessionEvent::UserMessage(_) => {
                            notify = true;
                        }
                        SessionEvent::AssistantDone { message_id } => {
                            if let Some(active) = entry.active_turn.as_mut()
                                && let Some(id) = message_id
                                && let Some(step) = active.steps.last_mut()
                            {
                                step.message_id = Some(id);
                            }
                            notify = true;
                        }
                        SessionEvent::ToolPending(ev) => {
                            let active = entry
                                .active_turn
                                .get_or_insert_with(ActiveTurnView::default);
                            if find_active_tool_mut(active, &ev.call_id).is_none() {
                                let step = current_step_for_tool_mut(active, None);
                                step.tools.push(ActiveToolView {
                                    call_id: ev.call_id,
                                    name: ev.name.clone(),
                                    summary: ev.name,
                                    arguments: None,
                                    status: "pending".to_string(),
                                    output: String::new(),
                                });
                            }
                        }
                        SessionEvent::ToolStarted(ev) => {
                            let summary = restore(&ev.summary);
                            let arguments = ev.arguments.as_deref().map(restore);
                            let active = entry
                                .active_turn
                                .get_or_insert_with(ActiveTurnView::default);
                            if let Some(tool) = find_active_tool_mut(active, &ev.call_id) {
                                tool.name = ev.name;
                                tool.summary = summary;
                                tool.arguments = arguments;
                                tool.status = "running".to_string();
                            } else {
                                let step = current_step_for_tool_mut(active, None);
                                step.tools.push(ActiveToolView {
                                    call_id: ev.call_id,
                                    name: ev.name,
                                    summary,
                                    arguments,
                                    status: "running".to_string(),
                                    output: String::new(),
                                });
                            }
                            notify = true;
                        }
                        SessionEvent::ToolOutputDelta(ev) => {
                            let chunk = restore(&ev.chunk);
                            if let Some(active) = entry.active_turn.as_mut()
                                && let Some(tool) = find_active_tool_mut(active, &ev.call_id)
                                && tool.output.len() < MAX_TOOL_OUTPUT_SNAPSHOT_BYTES
                            {
                                let remain = MAX_TOOL_OUTPUT_SNAPSHOT_BYTES - tool.output.len();
                                tool.output.push_str(truncate_utf8(&chunk, remain));
                            }
                        }
                        SessionEvent::ToolFinished(ev) => {
                            let outcome = match ev.outcome {
                                ToolOutcome::Success => "success",
                                ToolOutcome::Failure => "failure",
                            };
                            let summary = restore(&ev.summary);
                            let output = ev.output.as_deref().map(restore);
                            if let Some(active) = entry.active_turn.as_mut()
                                && let Some(tool) = find_active_tool_mut(active, &ev.call_id)
                            {
                                tool.summary = summary;
                                tool.status = outcome.to_string();
                                if let Some(output) = output
                                    && tool.output.is_empty()
                                {
                                    tool.output =
                                        truncate_utf8(&output, MAX_TOOL_OUTPUT_SNAPSHOT_BYTES)
                                            .to_string();
                                }
                            }
                            notify = true;
                        }
                        SessionEvent::ToolCancelled(ev) => {
                            if let Some(active) = entry.active_turn.as_mut()
                                && let Some(tool) = find_active_tool_mut(active, &ev.call_id)
                            {
                                tool.status = "cancelled".to_string();
                            }
                            notify = true;
                        }
                        SessionEvent::TurnFinished { outcome } => {
                            entry.status = match outcome {
                                TurnOutcome::Completed => "completed",
                                TurnOutcome::Failed => "failed",
                                TurnOutcome::Interrupted => "cancelled",
                                TurnOutcome::Aborted => "cancelled",
                            }
                            .to_string();
                            entry.active_turn = None;
                            notify = true;
                        }
                        SessionEvent::Interrupted => {
                            entry.status = "cancelled".to_string();
                            entry.active_turn = None;
                            notify = true;
                        }
                        SessionEvent::Error(_) => {
                            entry.status = "failed".to_string();
                            entry.active_turn = None;
                            notify = true;
                        }
                        SessionEvent::Done => {
                            if entry.status == "running" {
                                entry.status = "completed".to_string();
                            }
                            entry.active_turn = None;
                            notify = true;
                        }
                        _ => {}
                    }
                    let status = entry.status.clone();
                    let name = entry.agent_name.clone();
                    notify.then(|| {
                        state.push_event(
                            "child_session_activity",
                            json!({
                                "child_session_id": child_session_id,
                                "agent_name": name,
                                "parent_tool_call_id": parent_tool_call_id,
                                "status": status,
                            }),
                        )
                    })
                };
                if let Some(envelope) = envelope {
                    let _ = self.broadcast_tx.send(envelope);
                }
            }
            SessionTransportEvent::BackgroundSubagentCompleted {
                parent_tool_call_id,
                result,
            } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let status_str = result.status.as_str().to_string();
                    if let Some(entry) = state.child_turns.get_mut(&result.child_session_id) {
                        entry.status = status_str.clone();
                        entry.active_turn = None;
                    }
                    let parent_session_id = state.session.id.clone();
                    let child_session_id = result.child_session_id.clone();
                    let restore = |text: &str| {
                        crate::redact::restore_session_text(
                            &parent_session_id,
                            &crate::redact::restore_session_text(&child_session_id, text),
                        )
                    };
                    let summary = restore(&result.summary);
                    let mut structured_result = result.structured_result.clone();
                    structured_result.summary = restore(&structured_result.summary);
                    for item in structured_result
                        .findings
                        .iter_mut()
                        .chain(structured_result.files_read.iter_mut())
                        .chain(structured_result.files_changed.iter_mut())
                        .chain(structured_result.commands_run.iter_mut())
                        .chain(structured_result.validation.iter_mut())
                        .chain(structured_result.blockers.iter_mut())
                        .chain(structured_result.next_steps.iter_mut())
                    {
                        *item = restore(item);
                    }
                    if let Some(raw) = structured_result.raw_excerpt.as_mut() {
                        *raw = restore(raw);
                    }
                    state.push_event(
                        "child_session_summary",
                        json!({
                            "run_id": result.run_id,
                            "child_session_id": result.child_session_id,
                            "agent_name": result.agent_name,
                            "parent_tool_call_id": parent_tool_call_id,
                            "status": status_str,
                            "summary": summary,
                            "structured_result": structured_result,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::Notice(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "notice",
                        json!({
                            "message": ev.message,
                            "kind": format!("{:?}", ev.kind).to_ascii_lowercase(),
                            "message_id": ev.message_id.map(|id| id.key()),
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::ProcessIssue(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "error",
                        json!({
                            "message": ev.message,
                            "code": "process_issue",
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::UserShellRejected {
                id,
                session_id,
                error,
            } => {
                let command = self.seen_shell_command(&id).unwrap_or_default();
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.pending_shells.remove(&id);
                    let event_seq = Some(state.latest_seq + 1);
                    if !state.shells.iter().any(|shell| shell.id == id) {
                        state.shells.push(ShellView {
                            id: id.clone(),
                            session_id: session_id.clone(),
                            command: command.clone(),
                            sequence: None,
                            event_seq,
                            status: ShellStatus::Error,
                            stdout: String::new(),
                            stderr: String::new(),
                            stdout_truncated: false,
                            stderr_truncated: false,
                            exit_code: None,
                            cancelled: false,
                            error: Some(error.clone()),
                        });
                    }
                    state.push_event(
                        "user_shell_rejected",
                        json!({
                            "id": id,
                            "session_id": session_id,
                            "command": command,
                            "error": error,
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::Error(ev) => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "error",
                        json!({
                            "message": ev.message,
                            "code": "session_error",
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::SettingChangeFailed { command } => {
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.push_event(
                        "error",
                        json!({
                            "message": format!("setting change failed: {command:?}"),
                            "code": "setting_change_failed",
                        }),
                    )
                };
                let _ = self.broadcast_tx.send(envelope);
            }
            SessionTransportEvent::TurnFinished { outcome } => {
                let outcome_str = match outcome {
                    TurnOutcome::Completed => "completed",
                    TurnOutcome::Failed => "failed",
                    TurnOutcome::Interrupted => "interrupted",
                    TurnOutcome::Aborted => "aborted",
                };
                self.clear_pending_interactions();
                let (envelope, workspace_name, session_id) = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.session.status = SessionRunStatus::Idle;
                    state.active_turn = None;
                    state.pending_permissions.clear();
                    state.pending_questions.clear();
                    let env = state.push_event("turn_finished", json!({ "outcome": outcome_str }));
                    (env, state.workspace_name.clone(), state.session.id.clone())
                };
                let _ = self.broadcast_tx.send(envelope);
                self.notify_global_status();
                if self.active_sse_clients.load(Ordering::Acquire) == 0 {
                    let body = match outcome {
                        TurnOutcome::Completed => "任务已完成",
                        TurnOutcome::Failed => "任务执行失败",
                        TurnOutcome::Interrupted => "任务已中断",
                        TurnOutcome::Aborted => "任务已中止",
                    };
                    self.spawn_push(PushNotificationPayload {
                        kind: "turn_finished".to_string(),
                        title: format!("letcode · {workspace_name}"),
                        body: body.to_string(),
                        session_id,
                        request_id: None,
                        url: "/".to_string(),
                    });
                }
            }
            _ => {}
        }
        if tasks_changed {
            self.broadcast_tasks_snapshot();
        }
    }

    fn broadcast_tasks_snapshot(&self) {
        let mut state = self.state.write().expect("bridge state lock poisoned");
        let tasks = state.tasks.snapshot();
        let envelope = state.push_event("tasks_snapshot", json!({ "tasks": tasks }));
        let _ = self.broadcast_tx.send(envelope);
    }

    fn register_permission(
        self: &Arc<Self>,
        event: PermissionRequestEvent,
        handle: RunnerPermissionRequest,
        child_session_id: Option<String>,
        agent_name: Option<String>,
    ) {
        let request_id = format!(
            "perm-{}",
            self.next_request_id.fetch_add(1, Ordering::Relaxed)
        );
        let restore_id = child_session_id
            .clone()
            .unwrap_or_else(|| self.current_session_id());
        let parent_id = self.current_session_id();
        let restore = |text: &str| {
            let restored = crate::redact::restore_session_text(&restore_id, text);
            if restore_id != parent_id {
                crate::redact::restore_session_text(&parent_id, &restored)
            } else {
                restored
            }
        };
        let view = PendingPermissionView {
            request_id: request_id.clone(),
            call_id: event.call_id,
            tool_name: event.tool_name.clone(),
            summary: restore(&event.summary),
            arguments: event.arguments.as_deref().map(restore),
            rationale: event.rationale.as_deref().map(restore),
            origin_label: event.origin_label,
            can_allow_always: event.can_allow_always,
            grant_summary: event.grant_summary.as_deref().map(restore),
            child_session_id,
            agent_name: agent_name.clone(),
        };
        self.pending_permissions
            .lock()
            .expect("pending_permissions lock poisoned")
            .insert(
                request_id.clone(),
                PendingPermissionEntry {
                    view: view.clone(),
                    handle,
                },
            );
        let (envelope, workspace_name, session_id) = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            state.pending_permissions.push(view.clone());
            let env =
                state.push_event("permission_requested", serde_json::to_value(&view).unwrap());
            (env, state.workspace_name.clone(), state.session.id.clone())
        };
        let _ = self.broadcast_tx.send(envelope);
        self.notify_global_status();

        let body = match agent_name {
            Some(agent) => format!("子代理 {agent} 请求权限：{}", event.tool_name),
            None => format!("需要权限审批：{}", event.tool_name),
        };
        self.schedule_interaction_push(
            InteractionKind::Permission,
            request_id.clone(),
            PushNotificationPayload {
                kind: "permission_requested".to_string(),
                title: format!("letcode · {workspace_name}"),
                body,
                session_id,
                request_id: Some(request_id),
                url: "/".to_string(),
            },
        );
    }

    fn register_question(
        self: &Arc<Self>,
        request: QuestionRequest,
        handle: RunnerQuestionRequest,
        child_session_id: Option<String>,
    ) {
        let request_id = format!("q-{}", self.next_request_id.fetch_add(1, Ordering::Relaxed));
        let restore_id = child_session_id
            .clone()
            .unwrap_or_else(|| self.current_session_id());
        let parent_id = self.current_session_id();
        let restore = |text: &str| {
            let restored = crate::redact::restore_session_text(&restore_id, text);
            if restore_id != parent_id {
                crate::redact::restore_session_text(&parent_id, &restored)
            } else {
                restored
            }
        };
        let questions = request
            .questions
            .into_iter()
            .map(|mut q| {
                q.question = restore(&q.question);
                q.header = restore(&q.header);
                for opt in &mut q.options {
                    opt.label = restore(&opt.label);
                    opt.description = restore(&opt.description);
                }
                q
            })
            .collect();
        let view = PendingQuestionView {
            request_id: request_id.clone(),
            questions,
            child_session_id,
        };
        self.pending_questions
            .lock()
            .expect("pending_questions lock poisoned")
            .insert(
                request_id.clone(),
                PendingQuestionEntry {
                    view: view.clone(),
                    handle,
                },
            );
        let (envelope, workspace_name, session_id) = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            state.pending_questions.push(view.clone());
            let env = state.push_event("question_requested", serde_json::to_value(&view).unwrap());
            (env, state.workspace_name.clone(), state.session.id.clone())
        };
        let _ = self.broadcast_tx.send(envelope);
        self.notify_global_status();

        self.schedule_interaction_push(
            InteractionKind::Question,
            request_id.clone(),
            PushNotificationPayload {
                kind: "question_requested".to_string(),
                title: format!("letcode · {workspace_name}"),
                body: "Agent 有待回答的问题".to_string(),
                session_id,
                request_id: Some(request_id),
                url: "/".to_string(),
            },
        );
    }

    fn schedule_interaction_push(
        self: &Arc<Self>,
        kind: InteractionKind,
        request_id: String,
        payload: PushNotificationPayload,
    ) {
        if !self.push.enabled() {
            return;
        }
        if self.active_sse_clients.load(Ordering::Acquire) == 0 {
            self.spawn_push(payload);
            return;
        }
        let delay = self.push.idle_delay();
        let bridge = self.clone();
        tokio::spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let still_pending = match kind {
                InteractionKind::Permission => bridge
                    .pending_permissions
                    .lock()
                    .expect("pending_permissions lock poisoned")
                    .contains_key(&request_id),
                InteractionKind::Question => bridge
                    .pending_questions
                    .lock()
                    .expect("pending_questions lock poisoned")
                    .contains_key(&request_id),
            };
            if still_pending {
                bridge.push.send_notification(payload).await;
            }
        });
    }

    fn spawn_push(&self, payload: PushNotificationPayload) {
        if !self.push.enabled() {
            return;
        }
        let push = self.push.clone();
        tokio::spawn(async move {
            push.send_notification(payload).await;
        });
    }

    fn clear_pending_interactions(&self) {
        self.pending_permissions
            .lock()
            .expect("pending_permissions lock poisoned")
            .clear();
        self.pending_questions
            .lock()
            .expect("pending_questions lock poisoned")
            .clear();
    }
}

#[derive(Clone, Copy)]
enum InteractionKind {
    Permission,
    Question,
}

pub(crate) struct SseClientGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
struct DeltaCoalescer {
    pending: Option<CoalescedBatch>,
}

enum CoalescedBatch {
    Assistant {
        message_id: Option<String>,
        delta: String,
    },
    Reasoning {
        item_id: String,
        delta: String,
    },
    ToolOutput {
        call_id: String,
        stream: &'static str,
        chunk: String,
    },
}

impl DeltaCoalescer {
    fn can_merge_assistant(&self, message_id: &Option<String>) -> bool {
        match &self.pending {
            None => true,
            Some(CoalescedBatch::Assistant {
                message_id: current,
                ..
            }) => current == message_id,
            _ => false,
        }
    }

    fn can_merge_reasoning(&self, item_id: &str) -> bool {
        match &self.pending {
            None => true,
            Some(CoalescedBatch::Reasoning {
                item_id: current, ..
            }) => current == item_id,
            _ => false,
        }
    }

    fn can_merge_tool_output(&self, call_id: &str, stream: &'static str) -> bool {
        match &self.pending {
            None => true,
            Some(CoalescedBatch::ToolOutput {
                call_id: current_id,
                stream: current_stream,
                ..
            }) => current_id == call_id && *current_stream == stream,
            _ => false,
        }
    }

    fn push_assistant(&mut self, message_id: Option<String>, delta: &str) {
        match &mut self.pending {
            Some(CoalescedBatch::Assistant { delta: buf, .. }) => buf.push_str(delta),
            _ => {
                self.pending = Some(CoalescedBatch::Assistant {
                    message_id,
                    delta: delta.to_string(),
                });
            }
        }
    }

    fn push_reasoning(&mut self, item_id: String, delta: &str) {
        match &mut self.pending {
            Some(CoalescedBatch::Reasoning { delta: buf, .. }) => buf.push_str(delta),
            _ => {
                self.pending = Some(CoalescedBatch::Reasoning {
                    item_id,
                    delta: delta.to_string(),
                });
            }
        }
    }

    fn push_tool_output(&mut self, call_id: String, stream: &'static str, chunk: &str) {
        match &mut self.pending {
            Some(CoalescedBatch::ToolOutput { chunk: buf, .. }) => buf.push_str(chunk),
            _ => {
                self.pending = Some(CoalescedBatch::ToolOutput {
                    call_id,
                    stream,
                    chunk: chunk.to_string(),
                });
            }
        }
    }

    fn take(&mut self) -> Option<CoalescedBatch> {
        self.pending.take()
    }
}

fn push_reasoning_delta(
    active: &mut ActiveTurnView,
    item_id: Option<&str>,
    delta: &str,
    event_seq: Option<u64>,
) {
    if delta.is_empty() {
        return;
    }
    let reuse = active.steps.last().is_some_and(|step| {
        !step.reasoning_done
            && step.tools.is_empty()
            && step.assistant_text.is_empty()
            && (item_id.is_none()
                || step.reasoning_item_id.is_none()
                || step.reasoning_item_id.as_deref() == item_id)
    });
    if !reuse {
        active.steps.push(ActiveTurnStepView {
            event_seq,
            ..ActiveTurnStepView::default()
        });
    }
    let step = active.steps.last_mut().expect("step inserted");
    if let Some(id) = item_id {
        step.reasoning_item_id = Some(id.to_string());
    }
    step.reasoning.push_str(delta);
}

fn finish_reasoning(
    active: &mut ActiveTurnView,
    item_id: Option<&str>,
    text: &str,
    event_seq: Option<u64>,
) {
    let target_idx = if let Some(id) = item_id {
        active
            .steps
            .iter()
            .rposition(|step| step.reasoning_item_id.as_deref() == Some(id))
    } else {
        None
    }
    .or_else(|| {
        active.steps.last().and_then(|step| {
            (!step.reasoning_done && step.tools.is_empty() && step.assistant_text.is_empty())
                .then_some(active.steps.len() - 1)
        })
    });

    let step = match target_idx {
        Some(idx) => &mut active.steps[idx],
        None => {
            active.steps.push(ActiveTurnStepView {
                event_seq,
                ..ActiveTurnStepView::default()
            });
            active.steps.last_mut().expect("step inserted")
        }
    };
    if let Some(id) = item_id {
        step.reasoning_item_id = Some(id.to_string());
    }
    if !text.is_empty() {
        step.reasoning = text.to_string();
    }
    step.reasoning_done = true;
}

fn push_assistant_delta(
    active: &mut ActiveTurnView,
    message_id: Option<&str>,
    delta: &str,
    event_seq: Option<u64>,
) {
    if delta.is_empty() {
        return;
    }
    let reuse = active.steps.last().is_some_and(|step| {
        step.tools.is_empty()
            && (step.message_id.is_none() || step.message_id.as_deref() == message_id)
    });
    if !reuse {
        active.steps.push(ActiveTurnStepView {
            event_seq,
            ..ActiveTurnStepView::default()
        });
    }
    let step = active.steps.last_mut().expect("step inserted");
    if !step.reasoning.is_empty() {
        step.reasoning_done = true;
    }
    if let Some(id) = message_id {
        step.message_id = Some(id.to_string());
    }
    step.assistant_text.push_str(delta);
}

fn current_step_for_tool_mut(
    active: &mut ActiveTurnView,
    event_seq: Option<u64>,
) -> &mut ActiveTurnStepView {
    if active.steps.is_empty() {
        active.steps.push(ActiveTurnStepView {
            event_seq,
            ..ActiveTurnStepView::default()
        });
    }
    let step = active.steps.last_mut().expect("step inserted");
    if !step.reasoning.is_empty() {
        step.reasoning_done = true;
    }
    step
}

fn find_active_tool_mut<'a>(
    active: &'a mut ActiveTurnView,
    call_id: &str,
) -> Option<&'a mut ActiveToolView> {
    active
        .steps
        .iter_mut()
        .rev()
        .find_map(|step| step.tools.iter_mut().find(|t| t.call_id == call_id))
}

fn todo_status_str(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Pending => "pending",
        TodoStatus::InProgress => "in_progress",
        TodoStatus::Blocked => "blocked",
        TodoStatus::Completed => "completed",
        TodoStatus::Cancelled => "cancelled",
    }
}

fn current_redact_status(enabled: bool) -> Option<String> {
    if !enabled {
        return None;
    }
    crate::redact::preparing().map(|state| match state {
        crate::redact::Preparing::Downloading { done, total } if total > 0 => {
            format!(
                "downloading:{}%",
                (done.saturating_mul(100) / total).min(100)
            )
        }
        crate::redact::Preparing::Downloading { .. } => "downloading".to_string(),
        crate::redact::Preparing::Loading => "loading".to_string(),
    })
}

fn mcp_server_view(
    entry: McpServerCatalogEntry,
    updating: bool,
    tools: Vec<McpToolView>,
) -> McpServerView {
    let (status, tool_count, error) = match entry.status {
        McpServerStatus::Disabled => ("disabled".to_string(), 0, None),
        McpServerStatus::Online { tool_count } => ("online".to_string(), tool_count, None),
        McpServerStatus::Offline { message } => ("offline".to_string(), 0, Some(message)),
    };
    McpServerView {
        name: entry.name,
        enabled: entry.enabled,
        status,
        tool_count,
        error,
        updating,
        tools,
    }
}

fn parse_reasoning_effort(raw: &str) -> Option<ModelReasoningEffort> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => Some(ModelReasoningEffort::None),
        "minimal" => Some(ModelReasoningEffort::Minimal),
        "low" => Some(ModelReasoningEffort::Low),
        "medium" => Some(ModelReasoningEffort::Medium),
        "high" => Some(ModelReasoningEffort::High),
        "xhigh" => Some(ModelReasoningEffort::Xhigh),
        "max" => Some(ModelReasoningEffort::Max),
        _ => None,
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn read_workspace_git_branch(workspace_dir: &std::path::Path) -> Option<String> {
    let branch = std::process::Command::new("git")
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .current_dir(workspace_dir)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|branch| branch.trim().to_string())
        .filter(|branch| !branch.is_empty());
    if branch.is_some() {
        return branch;
    }

    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(workspace_dir)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|commit| format!("detached@{}", commit.trim()))
        .filter(|commit| !commit.ends_with('@'))
}
