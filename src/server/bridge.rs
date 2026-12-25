use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, Sleep};

use crate::fake::FakeClient;
use crate::fast_mode::FastModeTier;
use crate::permission::PermissionMode;
use crate::projection::restore_latest_todo_snapshot;
use crate::request_builder::ModelReasoningEffort;
use crate::session::{
    InteractionError, InteractionId, InteractionOutcome, PermissionRequestEvent,
    PermissionResponse, SessionCommand, SessionEngineIngress, SessionEvent, SessionTransportEvent,
    ToolOutcome, TurnOutcome,
};
use crate::tool::mcp::{McpServerCatalogEntry, McpServerStatus};
use crate::tool::{QuestionRequest, QuestionResponse};
use crate::user_content::{UserMessageContent, UserMessageSubmission};
use crate::workflow_state::TodoStatus;

use super::manager::{ListUpdate, SessionManager};
use super::protocol::{
    ActiveToolView, ActiveTurnStepView, ActiveTurnView, ApiError, ChildSessionView, HistorySkills,
    McpServerView, McpToolView, ModelOptionView, PROTOCOL_VERSION, PendingPermissionView,
    PendingQuestionView, PermissionDecisionKind, PromptCompositionView, QueuedPromptView,
    ServerEventEnvelope, ServerSnapshot, SessionMetaView, SessionRunStatus, SessionStatusChange,
    SessionSummaryView, SettingsSnapshotView, ShellStatus, ShellView, SkillCardView, TodoItemView,
    TokenUsageView, UpdateSettingsRequest,
};
use super::push::{PushManager, PushNotificationPayload};
use super::running_tasks::{RunningTasks, StopOutcome};

const MAX_BUFFER_EVENTS: usize = 3_000;
const MAX_BUFFER_BYTES: usize = 8 * 1024 * 1024;
const COALESCE_WINDOW: Duration = Duration::from_millis(40);
const BROADCAST_CAPACITY: usize = 512;

fn check_shell_command(id: &str, existing_command: &str, command: &str) -> Result<(), ApiError> {
    if existing_command == command {
        Ok(())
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
use crate::session::output::OutputWindow;
use crate::tool::ToolOutputStream;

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

fn interaction_id(request_id: &str, prefix: &str) -> Result<InteractionId, ApiError> {
    request_id
        .strip_prefix(prefix)
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ApiError::conflict("interaction not found or already resolved"))
}

fn interaction_error(error: InteractionError) -> ApiError {
    match error {
        InteractionError::Invalid(message) => ApiError::bad_request(message),
        InteractionError::Closed => ApiError::conflict(error.to_string()),
    }
}

struct ChildLiveState {
    agent_name: String,
    status: String,
    active_turn: Option<ActiveTurnView>,
    updated_at_ms: u64,
}

struct ShellSubmission {
    command: String,
    result: broadcast::Sender<Result<(), ApiError>>,
}

struct BridgeState {
    instance_id: String,
    updated_at_ms: u64,
    has_content: bool,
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
    shell_windows: HashMap<String, OutputWindow>,
    pending_shells: HashSet<String>,
    shell_submissions: HashMap<String, ShellSubmission>,
    seen_shells: IndexMap<String, String>,
    seen_submissions: IndexSet<String>,
    pending_submissions: HashMap<String, Vec<oneshot::Sender<Result<(), ApiError>>>>,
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
    fn new(initial: ServerInitialState, instance_id: String) -> Self {
        let workspace_name = initial
            .workspace_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("workspace")
            .to_string();
        let git_branch = read_workspace_git_branch(&initial.workspace_dir);
        Self {
            instance_id,
            updated_at_ms: now_unix_ms(),
            has_content: false,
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
            shell_windows: HashMap::new(),
            pending_shells: HashSet::new(),
            shell_submissions: HashMap::new(),
            seen_shells: IndexMap::new(),
            seen_submissions: IndexSet::new(),
            pending_submissions: HashMap::new(),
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

    fn bind_instance(&mut self, instance_id: String) {
        if self.instance_id != instance_id {
            self.instance_id = instance_id;
            self.ring.clear();
            self.ring_bytes = 0;
            self.latest_seq = 0;
            self.oldest_seq = 1;
            self.shell_submissions.clear();
            self.seen_shells.clear();
            self.shell_windows.clear();
            self.seen_submissions.clear();
            self.pending_submissions.clear();
            self.pending_permissions.clear();
            self.pending_questions.clear();
        }
    }

    fn resolve_shell_submission(&mut self, id: &str, result: Result<(), ApiError>) {
        let Some(submission) = self.shell_submissions.remove(id) else {
            return;
        };
        if result.is_ok() {
            self.seen_shells.insert(id.to_owned(), submission.command);
            if self.seen_shells.len() > MAX_SEEN_SUBMISSIONS {
                self.seen_shells.shift_remove_index(0);
            }
        } else {
            self.pending_shells.remove(id);
        }
        let _ = submission.result.send(result);
    }

    fn shell_views(&self) -> Vec<ShellView> {
        let mut shells = self.shells.clone();
        for shell in &mut shells {
            if let Some(window) = self.shell_windows.get(&shell.id) {
                for (stream, chunk) in window.chunks() {
                    match stream {
                        ToolOutputStream::Stdout => shell.stdout.push_str(chunk),
                        ToolOutputStream::Stderr => shell.stderr.push_str(chunk),
                    }
                }
            }
        }
        shells
    }

    fn snapshot(&self) -> ServerSnapshot {
        ServerSnapshot {
            instance_id: self.instance_id.clone(),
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
            shells: self.shell_views(),
            todos: self.todos.clone(),
            tasks: self.tasks.snapshot(),
            token_usage: self.token_usage.clone(),
            pending_permissions: self.pending_permissions.clone(),
            pending_questions: self.pending_questions.clone(),
        }
    }

    fn finish_permission(
        &mut self,
        id: InteractionId,
        decision: &str,
    ) -> Option<Arc<ServerEventEnvelope>> {
        let request_id = format!("perm-{id}");
        let index = self
            .pending_permissions
            .iter()
            .position(|item| item.request_id == request_id)?;
        let view = self.pending_permissions.remove(index);
        Some(self.push_event(
            "permission_resolved",
            json!({
                "request_id": request_id,
                "call_id": view.call_id,
                "tool_name": view.tool_name,
                "decision": decision,
            }),
        ))
    }

    fn finish_question(
        &mut self,
        id: InteractionId,
        action: &str,
    ) -> Option<Arc<ServerEventEnvelope>> {
        let request_id = format!("q-{id}");
        let index = self
            .pending_questions
            .iter()
            .position(|item| item.request_id == request_id)?;
        self.pending_questions.remove(index);
        Some(self.push_event(
            "question_resolved",
            json!({
                "request_id": request_id,
                "action": action,
            }),
        ))
    }

    fn push_event(&mut self, event_type: &str, payload: Value) -> Arc<ServerEventEnvelope> {
        self.latest_seq += 1;
        let seq = self.latest_seq;
        let envelope = Arc::new(ServerEventEnvelope {
            instance_id: self.instance_id.clone(),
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

struct PendingSubmission {
    state: Arc<RwLock<BridgeState>>,
    instance_id: String,
    id: String,
    result: Option<Result<(), ApiError>>,
}

impl Drop for PendingSubmission {
    fn drop(&mut self) {
        let mut state = self.state.write().expect("bridge state lock poisoned");
        if self.instance_id != state.instance_id {
            return;
        }
        let waiters = state
            .pending_submissions
            .remove(&self.id)
            .unwrap_or_default();
        let Some(result) = self.result.take() else {
            return;
        };
        if result.is_ok() {
            state.seen_submissions.insert(self.id.to_owned());
            if state.seen_submissions.len() > MAX_SEEN_SUBMISSIONS {
                state.seen_submissions.shift_remove_index(0);
            }
        }
        drop(state);
        for waiter in waiters {
            let _ = waiter.send(result.clone());
        }
    }
}

pub(crate) struct ServerBridge {
    ingress: SessionEngineIngress,
    state: Arc<RwLock<BridgeState>>,
    broadcast_tx: broadcast::Sender<Arc<ServerEventEnvelope>>,
    tasks_changed: Notify,
    owner: OnceLock<Weak<SessionManager>>,
    pub(super) global_tx: broadcast::Sender<ListUpdate>,
    shutdown_tx: watch::Sender<bool>,
    active_sse_clients: Arc<AtomicUsize>,
    push: Arc<PushManager>,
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
        let (global_tx, _) = broadcast::channel(super::manager::GLOBAL_BROADCAST_CAPACITY);
        Self::start_with_shared(ingress, event_rx, initial, push, global_tx)
    }

    pub(super) fn start_with_shared(
        ingress: SessionEngineIngress,
        event_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
        initial: ServerInitialState,
        push: Arc<PushManager>,
        global_tx: broadcast::Sender<ListUpdate>,
    ) -> Arc<Self> {
        let (broadcast_tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (shutdown_tx, _) = watch::channel(false);
        let instance_id = ingress.instance_id().to_string();
        let bridge = Arc::new(Self {
            ingress,
            state: Arc::new(RwLock::new(BridgeState::new(initial, instance_id))),
            broadcast_tx,
            tasks_changed: Notify::new(),
            owner: OnceLock::new(),
            global_tx,
            shutdown_tx,
            active_sse_clients: Arc::new(AtomicUsize::new(0)),
            push,
            task: Mutex::new(None),
        });
        let runner = bridge.clone();
        let handle = tokio::spawn(async move {
            runner.run_event_loop(event_rx).await;
        });
        *bridge.task.lock().expect("bridge task lock poisoned") = Some(handle);
        bridge
    }

    pub(super) fn attach(self: &Arc<Self>, manager: &Arc<SessionManager>) {
        self.owner.get_or_init(|| Arc::downgrade(manager));
        let stopped = *self.shutdown_tx.borrow();
        if stopped {
            manager.engine_exited(self);
        }
    }

    pub(super) fn has_content(&self) -> bool {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .has_content
    }

    pub(crate) fn status(&self) -> SessionRunStatus {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .session
            .status
    }

    #[cfg(test)]
    pub(super) fn interaction_manager(&self) -> crate::session::SessionManager {
        self.ingress.manager().clone()
    }

    pub(crate) fn has_permission(&self, request_id: &str) -> bool {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .pending_permissions
            .iter()
            .any(|view| view.request_id == request_id)
    }

    pub(crate) fn has_question(&self, request_id: &str) -> bool {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .pending_questions
            .iter()
            .any(|view| view.request_id == request_id)
    }

    pub(super) fn summary(&self) -> SessionSummaryView {
        let state = self.state.read().expect("bridge state lock poisoned");
        let is_empty_draft = !state.has_content
            && state.session.title.is_none()
            && state.session.status == SessionRunStatus::Idle
            && state.active_turn.is_none()
            && state.shells.is_empty()
            && state.queued_prompts.is_empty()
            && state.pending_permissions.is_empty()
            && state.pending_questions.is_empty()
            && state.projected_user_submissions.is_empty()
            && state.pending_shells.is_empty();
        SessionSummaryView {
            id: state.session.id.clone(),
            title: state.session.title.clone(),
            model: Some(state.settings.model_id.clone()),
            workspace_root: Some(state.workspace_dir.clone()),
            updated_at_ms: Some(state.updated_at_ms),
            archived: false,
            status: state.session.status,
            pending_permissions_count: state.pending_permissions.len(),
            pending_questions_count: state.pending_questions.len(),
            active: true,
            is_empty_draft,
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
        state.has_content = records
            .iter()
            .any(|record| record.event.is_session_content());
        if let Some(last) = records.last() {
            state.updated_at_ms = last.timestamp_ms as u64;
        }
        state.shells = shells;
        state.context_branch = context_branch;
        state.todos = todos;
        state.token_usage = token_usage;
    }

    pub(super) fn notify_global_status(&self) {
        let stopped = self.shutdown_tx.borrow();
        if !*stopped {
            let session = self.summary();
            let _ = self
                .global_tx
                .send(ListUpdate::Status(Arc::new(SessionStatusChange {
                    session_id: session.id.clone(),
                    status: session.status,
                    title: session.title.clone(),
                    pending_permissions_count: session.pending_permissions_count,
                    pending_questions_count: session.pending_questions_count,
                    active: true,
                    deleted: false,
                    session: Some(session),
                })));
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

    pub(crate) fn ensure_instance(&self, requested: Option<&str>) -> Result<(), ApiError> {
        let expected = requested
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| ApiError::bad_request("instance_id is required"))?;
        let state = self.state.read().expect("bridge state lock poisoned");
        let bound = self.ingress.handle();
        let current = self
            .ingress
            .manager()
            .get(bound.id())
            .ok_or_else(|| ApiError::not_found("session is no longer active"))?;
        if state.instance_id != expected || current.instance_id().to_string() != expected {
            return Err(ApiError::new(
                axum::http::StatusCode::CONFLICT,
                "instance_changed",
                "the session instance has changed",
            ));
        }
        Ok(())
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
        instance_id: Option<&str>,
        after_seq: Option<u64>,
    ) -> (
        String,
        u64,
        Option<ReplayResult>,
        broadcast::Receiver<Arc<ServerEventEnvelope>>,
    ) {
        let state = self.state.read().expect("bridge state lock poisoned");
        let rx = self.broadcast_tx.subscribe();
        let latest_seq = state.latest_seq;
        let replay = match instance_id {
            Some(id) if state.instance_id != id => Some(ReplayResult::ResyncRequired {
                latest_seq,
                reason: "instance_changed",
            }),
            None if after_seq.is_some() => Some(ReplayResult::ResyncRequired {
                latest_seq,
                reason: "instance_required",
            }),
            _ => after_seq.map(|cursor| state.replay_since(cursor)),
        };
        (state.instance_id.clone(), latest_seq, replay, rx)
    }

    pub(crate) fn register_sse_client(self: &Arc<Self>) -> SseClientGuard {
        self.active_sse_clients.fetch_add(1, Ordering::AcqRel);
        SseClientGuard {
            counter: self.active_sse_clients.clone(),
        }
    }

    pub(crate) async fn submit_once(
        &self,
        submission_id: &str,
        submit: impl std::future::Future<Output = Result<(), ApiError>> + Send + 'static,
    ) -> Result<(), ApiError> {
        let id = submission_id.trim();
        if id.is_empty() {
            return Err(ApiError::bad_request("submission_id must not be empty"));
        }
        let pending = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            if state.seen_submissions.contains(id) {
                return Ok(());
            }
            if let Some(waiters) = state.pending_submissions.get_mut(id) {
                let (tx, rx) = oneshot::channel();
                waiters.push(tx);
                Err(rx)
            } else {
                state.pending_submissions.insert(id.to_owned(), Vec::new());
                Ok(PendingSubmission {
                    state: Arc::clone(&self.state),
                    instance_id: state.instance_id.clone(),
                    id: id.to_owned(),
                    result: None,
                })
            }
        };
        match pending {
            Ok(mut request) => tokio::spawn(async move {
                let result = submit.await;
                request.result = Some(result.clone());
                drop(request);
                result
            })
            .await
            .map_err(|error| ApiError::internal(format!("submission task failed: {error}")))?,

            Err(waiter) => waiter
                .await
                .map_err(|_| ApiError::conflict("submission interrupted"))?,
        }
    }

    pub(crate) fn submit_prompt(
        &self,
        submission_id: String,
        content: UserMessageContent,
        history_skills: Option<HistorySkills>,
    ) -> Result<(), ApiError> {
        if content.is_empty() {
            return Err(ApiError::bad_request(
                "prompt must include text, attachments or skills",
            ));
        }
        let text = content.text.clone();
        let selected_skills = content.selected_skills.clone();
        let attachments = content
            .attachments
            .iter()
            .map(|att| json!({ "id": att.id, "label": att.label, "mime": att.mime }))
            .collect::<Vec<_>>();
        let submission = UserMessageSubmission::new(submission_id.clone(), content);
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
                        "text": text,
                        "selected_skills": selected_skills,
                        "attachments": attachments,
                        "queued": false,
                    }),
                )
            } else {
                let view = QueuedPromptView {
                    submission_id,
                    text,
                    selected_skills,
                    history_skills,
                    attachment_count: attachments.len(),
                };
                state.queued_prompts.push(view.clone());
                state.push_event(
                    "queued_prompt_accepted",
                    serde_json::to_value(&view).unwrap(),
                )
            };
            let _ = self.broadcast_tx.send(envelope);
        }
        self.notify_global_status();
        Ok(())
    }

    pub(crate) async fn retry_message(
        &self,
        session_id: &str,
        target_entry_id: String,
        submission_id: String,
        content: UserMessageContent,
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
        self.ingress
            .handle()
            .retry_message(
                target_entry_id,
                UserMessageSubmission::new(submission_id, content),
            )
            .await
            .map_err(|error| ApiError::conflict(error.to_string()))
    }

    pub(crate) fn cancel_queued_prompt(&self, submission_id: String) -> Result<(), ApiError> {
        if submission_id.trim().is_empty() {
            return Err(ApiError::bad_request("submission_id must not be empty"));
        }
        self.submit_command(SessionCommand::CancelQueuedPrompt(submission_id))
    }

    pub(crate) fn shells(&self) -> Vec<ShellView> {
        self.state
            .read()
            .expect("bridge state lock poisoned")
            .shell_views()
    }

    pub(crate) async fn submit_shell(&self, id: String, command: String) -> Result<(), ApiError> {
        let id = id.trim().to_string();
        if id.is_empty() {
            return Err(ApiError::bad_request("shell id must not be empty"));
        }
        if command.trim().is_empty() {
            return Err(ApiError::bad_request("shell command must not be empty"));
        }
        let mut receiver = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            if let Some(existing) = state.seen_shells.get(&id) {
                return check_shell_command(&id, existing, &command);
            }
            if let Some(pending) = state.shell_submissions.get(&id) {
                check_shell_command(&id, &pending.command, &command)?;
                pending.result.subscribe()
            } else {
                let handle = self.ingress.handle();
                let (tx, rx) = broadcast::channel(1);
                state.pending_shells.insert(id.clone());
                state.shell_submissions.insert(
                    id.clone(),
                    ShellSubmission {
                        command: command.clone(),
                        result: tx.clone(),
                    },
                );
                let shared = Arc::clone(&self.state);
                tokio::spawn(async move {
                    let result = handle
                        .start_shell(id.clone(), command)
                        .await
                        .map_err(|error| ApiError::conflict(error.to_string()));
                    let mut state = shared.write().expect("bridge state lock poisoned");
                    if state
                        .shell_submissions
                        .get(&id)
                        .is_some_and(|pending| pending.result.same_channel(&tx))
                    {
                        state.resolve_shell_submission(&id, result);
                    }
                });
                rx
            }
        };
        receiver
            .recv()
            .await
            .map_err(|_| ApiError::conflict("shell submission interrupted"))?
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
        let id = interaction_id(request_id, "perm-")?;
        let response = match decision {
            PermissionDecisionKind::AllowOnce => PermissionResponse::AllowOnce,
            PermissionDecisionKind::AllowAlways => PermissionResponse::AllowAlways,
            PermissionDecisionKind::Deny => PermissionResponse::Deny,
        };
        self.ingress
            .manager()
            .respond_permission(id, response)
            .map_err(interaction_error)?;
        self.interaction_ended(id, InteractionOutcome::Permission(response));
        Ok(())
    }

    pub(crate) fn respond_question(
        &self,
        request_id: &str,
        answers: Option<Vec<Vec<String>>>,
        cancel_reason: Option<String>,
    ) -> Result<(), ApiError> {
        let id = interaction_id(request_id, "q-")?;
        let manager = self.ingress.manager();
        let outcome = if let Some(answers) = answers {
            manager
                .answer_question(id, QuestionResponse { answers })
                .map_err(interaction_error)?;
            InteractionOutcome::Answered
        } else {
            let reason = cancel_reason
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "question cancelled by user".to_string());
            manager
                .cancel_question(id, reason)
                .map_err(interaction_error)?;
            InteractionOutcome::Cancelled
        };
        self.interaction_ended(id, outcome);
        Ok(())
    }

    fn interaction_ended(&self, id: InteractionId, outcome: InteractionOutcome) {
        let mut state = self.state.write().expect("bridge state lock poisoned");
        let envelope = match outcome {
            InteractionOutcome::Permission(response) => {
                let decision = match response {
                    PermissionResponse::AllowOnce => "allow_once",
                    PermissionResponse::AllowAlways => "allow_always",
                    PermissionResponse::Deny => "deny",
                };
                state.finish_permission(id, decision)
            }
            InteractionOutcome::Answered => state.finish_question(id, "answered"),
            InteractionOutcome::Cancelled => state
                .finish_question(id, "cancelled")
                .or_else(|| state.finish_permission(id, "cancelled")),
        };
        if let Some(envelope) = envelope {
            let _ = self.broadcast_tx.send(envelope);
            drop(state);
            self.notify_global_status();
        }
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
        self.shutdown_tx.send_replace(true);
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
            .map_err(|error| ApiError::not_found(error.to_string()))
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
                        self.shutdown_tx.send_replace(true);
                        if let Some(manager) = self.owner.get().and_then(Weak::upgrade) {
                            manager.engine_exited(&self);
                        }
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
                            if !coalescer.can_merge_tool_output(&ev.call_id, ev.stream) {
                                self.flush_coalesced(&mut coalescer);
                            }
                            coalescer.push_tool_output(ev.call_id, ev.stream, &ev.chunk);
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
                {
                    tool.output.push(stream, &chunk);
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
                    state.has_content = true;
                    state.updated_at_ms = now_unix_ms();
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
                                "selected_skills": ev.content.selected_skills,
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
                    state.has_content = true;
                    state.updated_at_ms = now_unix_ms();
                    state.pending_shells.remove(&id);
                    state.resolve_shell_submission(&id, Ok(()));
                    state
                        .shell_windows
                        .insert(id.clone(), OutputWindow::default());
                    let view = super::routes::started_shell_view(
                        &id,
                        &command,
                        &session_id,
                        sequence,
                        Some(state.latest_seq + 1),
                    );
                    if let Some(shell) = state.shells.iter_mut().find(|shell| shell.id == id) {
                        *shell = view;
                    } else {
                        state.shells.push(view);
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
                self.notify_global_status();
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
                    if let Some(window) = state.shell_windows.get_mut(&id) {
                        window.push(stream, &chunk);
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
                    state.shell_windows.remove(&id);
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
                            output: OutputWindow::default(),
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
                            output: OutputWindow::default(),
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
                            tool.output.push(ToolOutputStream::Stdout, output);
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
                                "selected_skills": prompt.content.selected_skills,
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
            SessionTransportEvent::PermissionRequested { event, id } => {
                self.register_permission(event, id, None, None);
            }
            SessionTransportEvent::ChildPermissionRequested {
                child_session_id,
                agent_name,
                event,
                id,
                ..
            } => {
                self.register_permission(event, id, Some(child_session_id), agent_name);
            }
            SessionTransportEvent::QuestionRequested { request, id } => {
                self.register_question(request, id, None);
            }
            SessionTransportEvent::ChildQuestionRequested {
                child_session_id,
                request,
                id,
            } => {
                self.register_question(request, id, Some(child_session_id));
            }
            SessionTransportEvent::InteractionEnded { id, outcome } => {
                self.interaction_ended(id, outcome);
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
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.bind_instance(self.ingress.instance_id().to_string());
                    state.has_content = false;
                    state.updated_at_ms = now_unix_ms();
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
                    if loaded {
                        state.bind_instance(self.ingress.instance_id().to_string());
                        state.has_content = history_records
                            .iter()
                            .any(|record| record.event.is_session_content());
                        state.updated_at_ms = history_records
                            .last()
                            .map_or_else(now_unix_ms, |record| record.timestamp_ms as u64);
                    }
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
                                    output: OutputWindow::default(),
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
                                    output: OutputWindow::default(),
                                });
                            }
                            notify = true;
                        }
                        SessionEvent::ToolOutputDelta(ev) => {
                            let chunk = restore(&ev.chunk);
                            if let Some(active) = entry.active_turn.as_mut()
                                && let Some(tool) = find_active_tool_mut(active, &ev.call_id)
                            {
                                tool.output.push(ev.stream, &chunk);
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
                                    tool.output.push(ToolOutputStream::Stdout, &output);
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
                let envelope = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    let command = state.seen_shells.get(&id).cloned().unwrap_or_default();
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
                let (envelope, workspace_name, session_id) = {
                    let mut state = self.state.write().expect("bridge state lock poisoned");
                    state.session.status = SessionRunStatus::Idle;
                    state.active_turn = None;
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
        id: InteractionId,
        child_session_id: Option<String>,
        agent_name: Option<String>,
    ) {
        let request_id = format!("perm-{id}");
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
        let (workspace_name, session_id) = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            let payload = serde_json::to_value(&view).unwrap();
            state.pending_permissions.push(view);
            let envelope = state.push_event("permission_requested", payload);
            let _ = self.broadcast_tx.send(envelope);
            (state.workspace_name.clone(), state.session.id.clone())
        };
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
        id: InteractionId,
        child_session_id: Option<String>,
    ) {
        let request_id = format!("q-{id}");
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
        let (workspace_name, session_id) = {
            let mut state = self.state.write().expect("bridge state lock poisoned");
            let payload = serde_json::to_value(&view).unwrap();
            state.pending_questions.push(view);
            let envelope = state.push_event("question_requested", payload);
            let _ = self.broadcast_tx.send(envelope);
            (state.workspace_name.clone(), state.session.id.clone())
        };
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
            if *bridge.shutdown_tx.borrow() {
                return;
            }
            let still_pending = match kind {
                InteractionKind::Permission => bridge.has_permission(&request_id),
                InteractionKind::Question => bridge.has_question(&request_id),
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
        stream: ToolOutputStream,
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

    fn can_merge_tool_output(&self, call_id: &str, stream: ToolOutputStream) -> bool {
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

    fn push_tool_output(&mut self, call_id: String, stream: ToolOutputStream, chunk: &str) {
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
