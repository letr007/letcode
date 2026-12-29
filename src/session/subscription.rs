use super::engine::{SessionEngineCommand, SessionEngineControl, SessionEngineProjection};
use super::handle::SessionClosed;
use super::list::Directory;
use super::manager::CloseReason;
use super::output::OutputState;
use super::runner::ModelCatalogEntry;
use super::tasks::{SessionTaskKind, SessionTaskStatus, SessionTasks};
use super::{InteractionId, SessionResumeSource, SessionTransportEvent, TokenUsageEvent};
use super::{SessionQueue, SessionQueueItem};
use crate::agent::Agent;
use crate::agent::request_builder::ModelReasoningEffort;
use crate::event_store::{TranscriptRecord, unix_timestamp_ms};
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::projection::workflow_state::TodoItem;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::mpsc;

type Sender = mpsc::UnboundedSender<SessionTransportEvent>;
type Receiver = mpsc::UnboundedReceiver<SessionTransportEvent>;

#[derive(Debug, Clone)]
pub(crate) struct SessionView {
    pub projection: SessionEngineProjection,
    pub runtime_context: Option<RuntimeActiveContext>,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub models: Vec<ModelCatalogEntry>,
    pub expert_models: IndexMap<String, String>,
    pub expert_allowed_models: IndexMap<String, Vec<String>>,
    pub expert_follow_main: std::collections::HashSet<String>,
    pub todos: Vec<TodoItem>,
    pub token_usage: Option<TokenUsageEvent>,
    pub running: bool,
    pub turn_timing: Option<crate::projection::timing::TurnTiming>,
    pub tool_started_at_ms: BTreeMap<String, u64>,
    pub(super) compacting: bool,
    pub(super) has_content: bool,
    pub(super) updated_at_ms: u128,
    starting_prompt: bool,
    pub queue: SessionQueue,
    pub output: OutputState,
    pub tasks: SessionTasks,
    pub members: super::SessionMembers,
    pub mcp_servers: indexmap::IndexMap<String, crate::tool::mcp::McpServerCatalogEntry>,
    pub mcp_updating: std::collections::BTreeSet<String>,
    pub user_shells: BTreeMap<String, SessionTransportEvent>,
    pub(super) carried_shells: BTreeMap<String, u64>,
    pub tools: BTreeMap<String, SessionTransportEvent>,
    pub interactions: BTreeMap<InteractionId, SessionTransportEvent>,
}

impl SessionView {
    pub(super) fn new(projection: SessionEngineProjection) -> Self {
        Self {
            projection,
            runtime_context: None,
            reasoning_effort: None,
            models: Vec::new(),
            expert_models: IndexMap::new(),
            expert_allowed_models: IndexMap::new(),
            expert_follow_main: Default::default(),
            todos: Vec::new(),
            token_usage: None,
            running: false,
            turn_timing: None,
            tool_started_at_ms: BTreeMap::new(),
            compacting: false,
            has_content: false,
            updated_at_ms: unix_timestamp_ms(),
            starting_prompt: false,
            queue: Default::default(),
            output: OutputState::default(),
            tasks: SessionTasks::default(),
            members: Default::default(),
            mcp_servers: Default::default(),
            mcp_updating: Default::default(),
            user_shells: BTreeMap::new(),
            carried_shells: BTreeMap::new(),
            tools: BTreeMap::new(),
            interactions: BTreeMap::new(),
        }
    }

    pub(super) fn installed(
        agent: &Agent,
        session_id: String,
        session_title: Option<String>,
        runtime_context: RuntimeActiveContext,
        model_label: String,
        api_key_configured: bool,
    ) -> Self {
        let mut view = Self::new(SessionEngineProjection {
            session_id,
            session_title,
            model_id: agent.route_display_name(),
            model_label,
            permission_mode_label: agent.permission_mode().to_string(),
            redact_enabled: agent.redaction_enabled(),
            fast_mode_tier: agent.fast_mode().and_then(|mode| mode.tier()),
            api_key_configured,
            fake_client: agent.fake_client(),
        });
        view.runtime_context = Some(runtime_context);
        view.reasoning_effort = agent.reasoning_effort();
        view.todos = agent.todos().to_vec();
        view
    }

    pub(super) fn busy(&self) -> bool {
        self.starting_prompt || self.running || self.compacting
    }

    pub(super) fn restore_history(&mut self, records: &[TranscriptRecord]) {
        self.has_content = records
            .iter()
            .any(|record| record.event.is_session_content());
        if let Some(last) = records.last() {
            self.updated_at_ms = last.timestamp_ms;
        }
    }

    pub(crate) fn apply(&mut self, event: &SessionTransportEvent) {
        use crate::projection::timing::{TurnTiming, now_ms};
        use SessionTransportEvent::*;
        self.output.apply(event);
        event.update_usage(&mut self.token_usage);
        self.tasks.apply(event, &self.projection.session_id);
        match event {
            ChildSessionEvent {
                child_session_id,
                agent_name,
                event,
                ..
            } => {
                self.members
                    .update(child_session_id, agent_name.as_deref(), event);
            }
            TurnStarted => {
                self.running = true;
                self.turn_timing = Some(TurnTiming::new(now_ms()));
            }
            ManualCompactionStarted | CompactionStarted => self.compacting = true,
            CompactionCommitted { .. }
            | CompactionNoProgress { .. }
            | CompactionFailed
            | CompactionCancelled => {
                self.compacting = false;
            }
            UserMessage(_) | AssistantPersisted { .. } => {
                if let UserMessage(message) = event
                    && let Some(handoff) = message.handoff
                {
                    self.turn_timing = Some(TurnTiming::new(handoff.started_at_ms));
                }
                self.has_content = true;
                self.updated_at_ms = unix_timestamp_ms();
            }
            TurnFinished { .. } => {
                self.running = false;
                self.turn_timing = None;
                self.compacting = false;
                self.tools.clear();
                self.tool_started_at_ms.clear();
            }
            ToolPending(pending) => {
                self.tools.insert(pending.call_id.clone(), event.clone());
            }
            ToolStarted(started) => {
                self.tool_started_at_ms
                    .insert(started.call_id.clone(), now_ms());
                self.tools.insert(started.call_id.clone(), event.clone());
            }
            ToolFinished(finished) => {
                self.tools.remove(&finished.call_id);
                self.tool_started_at_ms.remove(&finished.call_id);
            }
            ToolCancelled(cancelled) => {
                self.tools.remove(&cancelled.call_id);
                self.tool_started_at_ms.remove(&cancelled.call_id);
            }
            ToolBatchFinished => {
                self.tools.clear();
                self.tool_started_at_ms.clear();
            }
            UserShellStarted { id, .. } => {
                self.has_content = true;
                self.updated_at_ms = unix_timestamp_ms();
                self.carried_shells.remove(id);
                self.user_shells.insert(id.clone(), event.clone());
            }
            UserShellFinished { id, .. } => {
                self.user_shells.remove(id);
            }
            SessionTitleUpdated { session_id, title }
                if session_id == &self.projection.session_id =>
            {
                self.updated_at_ms = unix_timestamp_ms();
                self.projection.session_title = Some(crate::session::redact::restore_session_text(
                    session_id, title,
                ));
            }
            ModelChanged {
                model_id,
                reasoning_effort,
                fast_mode_tier,
            } => {
                self.projection.fast_mode_tier = *fast_mode_tier;
                self.projection.model_id = model_id.clone();
                self.reasoning_effort = reasoning_effort.clone();
            }
            TodoSnapshot(snapshot) => self.todos.clone_from(&snapshot.items),
            ModelCatalogUpdated(catalog) => self.models.clone_from(&catalog.models),
            ExpertAllowedModelsChanged {
                agent_name,
                model_ids,
                follow_main,
            } => {
                if *follow_main {
                    self.expert_follow_main.insert(agent_name.clone());
                } else {
                    self.expert_follow_main.remove(agent_name);
                }
                self.expert_allowed_models
                    .insert(agent_name.clone(), model_ids.clone());
            }
            McpToolsDiscovered(entries) => {
                self.mcp_servers = entries
                    .iter()
                    .map(|entry| (entry.name.clone(), entry.clone()))
                    .collect();
            }
            McpServerUpdating { name, updating } => {
                if *updating {
                    self.mcp_updating.insert(name.clone());
                } else {
                    self.mcp_updating.remove(name);
                }
            }
            McpServerUpdated(entry) => {
                self.mcp_updating.remove(&entry.name);
                self.mcp_servers.insert(entry.name.clone(), entry.clone());
            }
            PermissionModeChanged { mode } => self.projection.permission_mode_label = mode.clone(),
            ReasoningEffortChanged { effort } => self.reasoning_effort = Some(effort.clone()),
            FastModeTierChanged { tier } => self.projection.fast_mode_tier = *tier,
            FakeClientChanged { client } => self.projection.fake_client = *client,
            RedactionChanged { enabled } => self.projection.redact_enabled = *enabled,
            PermissionRequested { id, .. }
            | QuestionRequested { id, .. }
            | ChildPermissionRequested { id, .. }
            | ChildQuestionRequested { id, .. } => {
                self.interactions.insert(*id, event.clone());
                if let Some(timing) = &mut self.turn_timing
                    && matches!(event, PermissionRequested { .. } | QuestionRequested { .. })
                {
                    timing.set_waiting(true, now_ms());
                }
            }
            InteractionEnded { id, .. } => {
                self.interactions.remove(id);
                if let Some(timing) = &mut self.turn_timing {
                    let waiting = self.interactions.values().any(|event| {
                        matches!(event, PermissionRequested { .. } | QuestionRequested { .. })
                    });
                    timing.set_waiting(waiting, now_ms());
                }
            }
            RuntimeContextUpdated(update) => self.runtime_context = Some(update.context.clone()),
            SessionResumed {
                runtime_context,
                model_id,
                source,
                token_usage,
                records,
                expert_models,
                ..
            } => {
                self.token_usage.clone_from(token_usage);
                self.todos =
                    crate::projection::restore_latest_todo_snapshot(records).unwrap_or_default();
                self.expert_models.clone_from(expert_models);
                if let Some(model) = model_id {
                    self.projection.model_id = model.clone();
                }
                self.runtime_context = Some(runtime_context.clone());
                self.carried_shells.clear();
                if matches!(source, SessionResumeSource::Loaded) {
                    self.members = Default::default();
                    self.mcp_servers.clear();
                    self.mcp_updating.clear();
                    self.interactions.clear();
                } else {
                    for (id, event) in &self.user_shells {
                        if let UserShellStarted { sequence, .. } = event {
                            self.carried_shells.insert(id.clone(), *sequence);
                        }
                    }
                }
            }
            SessionStarted {
                runtime_context,
                expert_models,
                ..
            } => {
                self.expert_models.clone_from(expert_models);
                self.token_usage = None;
                self.todos.clear();
                self.runtime_context = Some(runtime_context.clone());
                self.members = Default::default();
                self.mcp_servers.clear();
                self.mcp_updating.clear();
                self.interactions.clear();
            }
            _ => {}
        }
    }
}

#[derive(Debug)]
pub(crate) struct SessionSubscription {
    pub view: SessionView,
    pub events: Receiver,
}

struct Subscriber {
    follow_selection: bool,
    tx: Sender,
}

pub(super) struct Published {
    view: SessionView,
    subscribers: Vec<Subscriber>,
    closed: bool,
    directory: Option<Directory>,
    relay: Option<super::child::ChildRelay>,
}

#[derive(Clone)]
pub(crate) struct Publication(Arc<Mutex<Published>>);

impl Published {
    fn broadcast(&mut self, event: SessionTransportEvent) {
        use SessionTransportEvent::*;
        if let Some(directory) = &self.directory
            && matches!(
                &event,
                TurnStarted
                    | TurnFinished { .. }
                    | UserMessage(_)
                    | AssistantPersisted { .. }
                    | SessionTitleUpdated { .. }
                    | ModelChanged { .. }
                    | QueueChanged(_)
                    | QueuedPromptAccepted { .. }
                    | UserShellStarted { .. }
                    | UserShellFinished { .. }
                    | PermissionRequested { .. }
                    | QuestionRequested { .. }
                    | ChildPermissionRequested { .. }
                    | ChildQuestionRequested { .. }
                    | InteractionEnded { .. }
                    | CompactionStarted
                    | ManualCompactionStarted
                    | CompactionCommitted { .. }
                    | CompactionNoProgress { .. }
                    | CompactionFailed
                    | CompactionCancelled
                    | SessionStarted { .. }
                    | SessionResumed { .. }
            )
        {
            directory.update(&self.view);
        }
        self.subscribers
            .retain(|subscriber| !subscriber.tx.is_closed());
        if let Some((last, others)) = self.subscribers.split_last() {
            for subscriber in others {
                let _ = subscriber.tx.send(event.clone());
            }
            let _ = last.tx.send(event);
        }
    }

    fn queue_changed(&mut self) {
        self.broadcast(SessionTransportEvent::QueueChanged(Arc::clone(
            &self.view.queue,
        )));
    }

    fn remove(&mut self, matches: impl Fn(&SessionQueueItem) -> bool) {
        if let Some(index) = self.view.queue.iter().position(matches) {
            Arc::make_mut(&mut self.view.queue).remove(index);
            self.queue_changed();
        }
    }
}

pub(super) struct ApplyingChange {
    publication: Publication,
}

impl Drop for ApplyingChange {
    fn drop(&mut self) {
        let mut state = self
            .publication
            .0
            .lock()
            .expect("session publication poisoned");
        state.remove(SessionQueueItem::is_change);
    }
}

impl Publication {
    pub(super) fn submit(
        &self,
        controls: &mpsc::UnboundedSender<SessionEngineControl>,
        control: SessionEngineControl,
    ) -> Result<bool, SessionClosed> {
        let mut state = self.0.lock().expect("session publication poisoned");
        let queued = state.view.busy() || !state.view.queue.is_empty();
        let pending = match &control {
            SessionEngineControl::Command(command) => SessionQueueItem::pending(command),
            _ => None,
        };
        let interrupt = matches!(control, SessionEngineControl::Interrupt);
        controls.send(control).map_err(|_| SessionClosed)?;
        if let Some(item) = pending {
            Arc::make_mut(&mut state.view.queue).push(item);
            state.queue_changed();
        } else if interrupt {
            let queue = Arc::make_mut(&mut state.view.queue);
            let len = queue.len();
            queue.retain(|item| !matches!(item, SessionQueueItem::Peer(_)));
            if queue.len() != len {
                state.queue_changed();
            }
        }
        Ok(queued)
    }

    pub(super) fn new(view: SessionView) -> Self {
        Self(Arc::new(Mutex::new(Published {
            view,
            subscribers: Vec::new(),
            closed: false,
            directory: None,
            relay: None,
        })))
    }

    pub(super) fn child(view: SessionView, relay: super::child::ChildRelay) -> Self {
        let publication = Self::new(view);
        publication
            .0
            .lock()
            .expect("session publication poisoned")
            .relay = Some(relay);
        publication
    }

    pub(super) fn attach(&self, directory: Directory) {
        let mut state = self.0.lock().expect("session publication poisoned");
        directory.update(&state.view);
        state.directory = Some(directory);
    }

    pub(super) fn members(&self) -> super::SessionMembers {
        self.0
            .lock()
            .expect("session publication poisoned")
            .view
            .members
            .clone()
    }

    pub(super) fn side_settings(&self) -> (super::settings::SessionInitialSettings, bool) {
        let state = self.0.lock().expect("session publication poisoned");
        let projection = &state.view.projection;
        let settings = super::settings::SessionInitialSettings {
            model_id: Some(projection.model_id.clone()),
            reasoning_effort: state.view.reasoning_effort.clone(),
            permission_mode: crate::configuration::PermissionMode::parse(
                &projection.permission_mode_label,
            ),
            fast_mode: projection.fast_mode_tier.map(Some),
            fake_client: Some(projection.fake_client),
        };
        (settings, projection.redact_enabled)
    }

    pub(super) fn shell_snapshot(&self) -> super::query::ShellSnapshot {
        let state = self.0.lock().expect("session publication poisoned");
        super::query::ShellSnapshot::from(&state.view)
    }

    pub(super) fn subscribe(&self, follow_selection: bool) -> SessionSubscription {
        let mut state = self.0.lock().expect("session publication poisoned");
        let (tx, events) = mpsc::unbounded_channel();
        state.subscribers.push(Subscriber {
            follow_selection,
            tx,
        });
        SessionSubscription {
            view: state.view.clone(),
            events,
        }
    }

    pub(super) fn replace(&self, mut view: SessionView) {
        let mut state = self.0.lock().expect("session publication poisoned");
        state
            .subscribers
            .retain(|subscriber| subscriber.follow_selection);
        view.models = std::mem::take(&mut state.view.models);
        view.expert_models = std::mem::take(&mut state.view.expert_models);
        view.expert_allowed_models = std::mem::take(&mut state.view.expert_allowed_models);
        view.expert_follow_main = std::mem::take(&mut state.view.expert_follow_main);
        let changed = !state.view.queue.is_empty();
        if changed {
            view.queue = Arc::new(
                state
                    .view
                    .queue
                    .iter()
                    .filter(|item| matches!(item, SessionQueueItem::Configuration))
                    .cloned()
                    .collect(),
            );
        }
        if let Some(directory) = &state.directory {
            directory.inactive(&state.view.projection.session_id, false);
        }
        state.view = view;
        if let Some(directory) = &state.directory {
            directory.update(&state.view);
        }
        if changed {
            state.queue_changed();
        }
    }

    pub(super) fn is_closed(&self) -> bool {
        self.0.lock().expect("session publication poisoned").closed
    }

    pub(super) fn close(&self, reason: CloseReason<'_>) -> bool {
        let mut state = self.0.lock().expect("session publication poisoned");
        if matches!(reason, CloseReason::Delete) && state.view.busy() {
            return false;
        }
        state.closed = true;
        state.directory = None;
        if let CloseReason::LogFailure(failure) = reason {
            state.broadcast(SessionTransportEvent::Error(super::ErrorEvent::new(
                failure,
            )));
        }
        state.subscribers.clear();
        true
    }

    pub(super) fn task_status(&self, kind: SessionTaskKind, id: &str) -> Option<SessionTaskStatus> {
        self.0
            .lock()
            .expect("session publication poisoned")
            .view
            .tasks
            .stop_status(kind, id)
    }

    pub(super) fn child_progress(&self, event: SessionTransportEvent) {
        let mut state = self.0.lock().expect("session publication poisoned");
        if state.closed {
            return;
        }
        state.view.apply(&event);
        state.broadcast(event);
    }

    pub(super) fn publish(
        &self,
        event: SessionTransportEvent,
        update: impl FnOnce(&mut SessionView),
    ) -> Result<(), SessionClosed> {
        let mut state = self.0.lock().expect("session publication poisoned");
        if state.closed {
            return Err(SessionClosed);
        }
        let child_finished =
            state.relay.is_some() && matches!(&event, SessionTransportEvent::TurnFinished { .. });
        let event = match &state.relay {
            Some(relay) => relay.forward(event),
            None => event,
        };
        state.view.apply(&event);
        update(&mut state.view);
        let remove_prompt = match &event {
            SessionTransportEvent::QueuedPromptAccepted { prompt } => {
                state.view.starting_prompt = true;
                Some(prompt.id.clone())
            }
            SessionTransportEvent::PromptCancelled { submission_id } => Some(submission_id.clone()),
            SessionTransportEvent::TurnStarted | SessionTransportEvent::TurnFinished { .. } => {
                state.view.starting_prompt = false;
                None
            }
            _ => None,
        };
        state.broadcast(event);
        if child_finished {
            state.closed = true;
            state.subscribers.clear();
        }
        if let Some(id) = remove_prompt {
            state
                .remove(|item| matches!(item, SessionQueueItem::Prompt(prompt) if prompt.id == id));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) enum SessionTransportEventSender {
    Direct(Sender),
    Live(Publication),
}

impl SessionTransportEventSender {
    pub(super) fn is_child(&self) -> bool {
        matches!(self, Self::Live(publication) if publication.0.lock().expect("session publication poisoned").relay.is_some())
    }

    pub(crate) fn channel() -> (Self, Receiver) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self::Direct(tx), rx)
    }

    pub(crate) fn send(&self, event: SessionTransportEvent) -> Result<(), SessionClosed> {
        self.send_with_view(event, |_| {})
    }

    pub(super) fn send_with_view(
        &self,
        event: SessionTransportEvent,
        update: impl FnOnce(&mut SessionView),
    ) -> Result<(), SessionClosed> {
        match self {
            Self::Direct(tx) => tx.send(event).map_err(|_| SessionClosed),
            Self::Live(publication) => publication.publish(event, update),
        }
    }

    pub(super) fn begin_idle(&self, command: &SessionEngineCommand) -> Option<ApplyingChange> {
        let Self::Live(publication) = self else {
            return None;
        };
        match command {
            SessionEngineCommand::Request(super::SessionCommand::SubmitPrompt(_)) => None,
            SessionEngineCommand::PeerMessage(peer) => {
                let mut state = publication.0.lock().expect("session publication poisoned");
                state.remove(|item| matches!(item, SessionQueueItem::Peer(message) if Arc::ptr_eq(message, peer)));
                None
            }
            command => SessionQueueItem::pending(command).map(|_| ApplyingChange {
                publication: publication.clone(),
            }),
        }
    }

    pub(super) fn downgrade(&self) -> WeakEventSender {
        match self {
            Self::Direct(tx) => WeakEventSender::Direct(tx.downgrade()),
            Self::Live(publication) => WeakEventSender::Live(Arc::downgrade(&publication.0)),
        }
    }
}

impl From<Sender> for SessionTransportEventSender {
    fn from(tx: Sender) -> Self {
        Self::Direct(tx)
    }
}

#[derive(Clone, Debug)]
pub(super) enum WeakEventSender {
    Direct(mpsc::WeakUnboundedSender<SessionTransportEvent>),
    Live(Weak<Mutex<Published>>),
}

impl WeakEventSender {
    pub(super) fn upgrade(&self) -> Option<SessionTransportEventSender> {
        Some(match self {
            Self::Direct(tx) => SessionTransportEventSender::Direct(tx.upgrade()?),
            Self::Live(publication) => {
                SessionTransportEventSender::Live(Publication(publication.upgrade()?))
            }
        })
    }
}
