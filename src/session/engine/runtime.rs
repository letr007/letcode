use super::control::{
    CommandQueue, IdleSessionOperation, SessionEngineCommand, SessionEngineControl,
    session_engine_command_as_idle_session_command,
};
use super::{SessionEngineConfig, compaction, mcp, send_missing_api_key_error};
use crate::agent::Agent;
use crate::peer::PeerRuntime;
use crate::permission::AutoReviewService;
use crate::session::child_view::ChildView;
use crate::session::handle::Lease;
use crate::session::interaction::Interactions;
use crate::session::navigation::Navigation;
use crate::session::restore::initial_session_metadata;
use crate::session::subscription::SessionTransportEventSender;
use crate::session::tasks::delivery::{BackgroundCompletion, Deliveries};
use crate::session::tasks::{SessionShellTasks, UserShells, shutdown_shells};
use crate::session::{
    AgentRunner, ErrorEvent, NoticeEvent, NoticeId, SessionTransportEvent, TranscriptRecorder,
    TurnOutcome,
};
use crate::subagent::SubagentPool;
use crate::workspace::Workspace;
use anyhow::{Result, anyhow};
use indexmap::IndexMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

mod replacement;
mod routing;
mod turn;

struct Runtime {
    agent: Agent,
    config: SessionEngineConfig,
    lease: Lease,
    workspace: Arc<Workspace>,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    interactions: Interactions,
    subagents: SubagentPool,
    reviewer: Arc<dyn AutoReviewService>,
    route_keys: Arc<Mutex<IndexMap<String, bool>>>,
    key_hints: Arc<Mutex<IndexMap<String, String>>>,
    mcp: mcp::McpRuntime,
    model_shells: SessionShellTasks,
    user_shells: UserShells,
    deliveries: Deliveries,
    commands: CommandQueue,
    peer: PeerRuntime,
    titles: SessionTransportEventSender,
    title_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
    child_view: ChildView,
    events: SessionTransportEventSender,
    control_tx: mpsc::UnboundedSender<SessionEngineControl>,
}

pub(super) async fn run(
    mut agent: Agent,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    mut config: SessionEngineConfig,
    lease: Lease,
    jev_reviewer: Option<Arc<dyn crate::permission::AutoReviewService>>,
    control_rx: mpsc::UnboundedReceiver<SessionEngineControl>,
    control_tx: mpsc::UnboundedSender<SessionEngineControl>,
    session_transport_tx: SessionTransportEventSender,
    subagent_runtime: SubagentPool,
    child_live_text: crate::session::child_view::ChildLiveText,
    child_event_tx: SessionTransportEventSender,
) -> Result<()> {
    let interactions = lease.interactions();
    let model_shells = lease.0.handle().shell_tasks();
    model_shells.set_redactor(agent.redactor());
    agent.shell_tasks = Some(Arc::new(model_shells.clone()));
    let workspace = Arc::clone(agent.workspace());
    let peer_ingress = lease.0.clone();
    let peer_runtime = match async {
        let (session_id, title) = initial_session_metadata(&transcript)?;
        let config_dir = config
            .mcp_config_path
            .parent()
            .ok_or_else(|| anyhow!("configuration path has no parent directory"))?;
        let runtime = crate::peer::PeerRuntime::start(
            config_dir,
            Some(workspace.root().to_owned()),
            session_id,
            title,
            move |message| {
                let _ = peer_ingress
                    .send_internal(SessionEngineCommand::PeerMessage(Arc::new(message)));
            },
        )
        .await?;
        let (discover, send) = crate::tool::peer::tools(runtime.client());
        agent.try_register_tool(discover)?;
        agent.try_register_tool(send)?;
        Ok::<_, anyhow::Error>(runtime)
    }
    .await
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = session_transport_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                format!("failed to start peer messaging: {error}"),
            )));
            return Ok(());
        }
    };
    let (peer_title_tx, peer_title_rx) = SessionTransportEventSender::channel();
    let mcp = mcp::McpRuntime::start(&mut agent, &config);
    let route_api_key_configured = Arc::new(Mutex::new(std::mem::take(
        &mut config.route_api_key_configured,
    )));
    let provider_api_key_hints = Arc::new(Mutex::new(std::mem::take(
        &mut config.provider_api_key_hints,
    )));
    let auto_review_service: Arc<dyn crate::permission::AutoReviewService> = match jev_reviewer {
        Some(service) => service,
        None => Arc::new(crate::session::auto_review::StickyAutoReviewer::new(
            subagent_runtime.clone(),
            config.sessions_dir.clone(),
            Arc::clone(&transcript),
            Some(crate::session::runner::subagent_event_sender(
                child_event_tx.clone(),
            )),
            Arc::clone(&route_api_key_configured),
            Arc::clone(&provider_api_key_hints),
            config.api_key_hint.clone(),
        )),
    };
    agent.set_auto_review_service(Some(Arc::clone(&auto_review_service)));
    agent.historian_runtime = Some(Arc::new(crate::session::historian::historian_runtime(
        subagent_runtime.clone(),
        config.sessions_dir.clone(),
        Arc::clone(&transcript),
        session_transport_tx.clone(),
        child_live_text.clone(),
    )));
    let commands = CommandQueue::new(control_rx);
    let deliveries = Deliveries::default();
    let user_shells = UserShells::new(agent.redactor());
    let child_view = ChildView::new(
        &transcript,
        &session_transport_tx,
        &config.sessions_dir,
        child_live_text,
    );

    Runtime {
        agent,
        config,
        lease,
        transcript,
        workspace,
        interactions,
        peer: peer_runtime,
        titles: peer_title_tx,
        title_rx: peer_title_rx,
        mcp,
        subagents: subagent_runtime,
        reviewer: auto_review_service,
        model_shells,
        user_shells,
        commands,
        deliveries,
        child_view,
        events: session_transport_tx,
        control_tx,
        key_hints: provider_api_key_hints,
        route_keys: route_api_key_configured,
    }
    .drive()
    .await
}

fn forward_title(
    peer: &PeerRuntime,
    events: &SessionTransportEventSender,
    event: SessionTransportEvent,
) -> Result<()> {
    if let SessionTransportEvent::SessionTitleUpdated { session_id, title } = &event
        && peer.client().info().address.session_id == *session_id
    {
        peer.update_session(session_id.clone(), Some(title.clone()))
            .map_err(|error| anyhow!("failed to update peer session title: {error}"))?;
    }
    let _ = events.send(event);
    Ok(())
}

impl Runtime {
    fn runner(
        &self,
        events: SessionTransportEventSender,
        completion: Option<Arc<Mutex<SessionTransportEventSender>>>,
    ) -> AgentRunner {
        AgentRunner::with_transcript(events, self.transcript.clone())
            .with_interactions(self.interactions.clone())
            .with_child_live_text(self.child_view.live_text.clone())
            .with_subagent_runtime_inner(
                self.subagents.clone(),
                self.config.sessions_dir.clone(),
                self.route_keys
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone(),
                self.key_hints
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone(),
                self.config.api_key_hint.clone(),
                Some(self.control_tx.clone()),
                Some(self.events.clone()),
                completion,
                None,
            )
    }

    fn report_error(&self, error: impl ToString) {
        let _ = self
            .events
            .send(SessionTransportEvent::Error(ErrorEvent::new(
                error.to_string(),
            )));
    }

    fn has_credentials(&self) -> bool {
        let keys = self
            .route_keys
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        super::active_route_has_api_key(&self.agent, &keys)
    }

    fn missing_credentials(&self) {
        let hints = self
            .key_hints
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        send_missing_api_key_error(
            &self.events,
            &self.agent.route_display_name(),
            &hints,
            &self.config.api_key_hint,
        );
    }

    async fn next_command(&mut self) -> Option<SessionEngineCommand> {
        loop {
            if self.commands.is_empty()
                && let Some(completion) = self.deliveries.next(&self.model_shells, &self.subagents)
            {
                self.commands.prioritize_completion(completion);
            }
            let mcp_phase = self.mcp.phase();
            let operation = tokio::select! {
                biased;
                Some(event) = self.title_rx.recv() => {
                    if let Err(error) = forward_title(&self.peer, &self.events, event) {
                        self.report_error(error);
                        return None;
                    }
                    continue;
                }
                discovery = self.mcp.next(), if mcp_phase != mcp::Phase::Ready => {
                    self.mcp.receive(&self.events, discovery).await;
                    continue;
                }
                operation = self.commands.next_ready(&self.subagents, mcp_phase) => operation?,
                _ = self.child_view.refresh_when_due() => continue,
            };
            if self.lease.is_closed() {
                return None;
            }
            match operation {
                IdleSessionOperation::Withdrawal(request, removed) => {
                    request.complete(removed, &self.events)
                }
                IdleSessionOperation::Interrupt => {}
                IdleSessionOperation::Command(SessionEngineCommand::IdleRequest {
                    command,
                    reply,
                }) => {
                    let _ = reply.send(Ok(()));
                    return Some(SessionEngineCommand::from_session_command(command));
                }
                IdleSessionOperation::Command(command) => return Some(command),
            }
        }
    }

    async fn drive(mut self) -> Result<()> {
        while let Some(command) = self.next_command().await {
            self.agent.refresh_mcp_catalog();
            let applying = self.events.begin_idle(&command);

            if let SessionEngineCommand::ConfigUpdate(update) = command {
                self.apply_config(update);
                continue;
            }
            if let SessionEngineCommand::RunShell { id, command, reply } = command {
                if let Some((branch, revision)) = self.user_shells.accept(
                    id,
                    command,
                    reply,
                    self.workspace.root(),
                    &self.transcript,
                    &self.events,
                    &self.control_tx,
                    self.peer.client().info().address.session_id,
                ) {
                    self.agent.adopt_fork(branch, revision);
                }
                continue;
            }
            match &command {
                SessionEngineCommand::CancelShell { id } => {
                    if let Err(error) = self.user_shells.cancel(id) {
                        let _ = self
                            .events
                            .send(SessionTransportEvent::Error(ErrorEvent::new(
                                error.to_string(),
                            )));
                    }
                    continue;
                }
                SessionEngineCommand::UserShellFinished { session_id, id } => {
                    if self.agent.session_id() == Some(session_id.as_str()) {
                        let result = self
                            .user_shells
                            .finish(id)
                            .await
                            .and_then(|()| self.agent.reload_runtime_snapshot_from_provider());
                        if let Err(error) = result {
                            let _ =
                                self.events
                                    .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                                        "failed to refresh user shell context: {error}"
                                    ))));
                        }
                    }
                    continue;
                }
                _ => {}
            }

            if let SessionEngineCommand::SetExpertAllowedModels {
                agent_name,
                model_ids,
                fallback_to_main,
            } = &command
            {
                self.set_expert_models(agent_name, model_ids, *fallback_to_main);
                continue;
            }
            if let SessionEngineCommand::SetModel(model) = command {
                self.set_model(model);
                continue;
            }
            if let SessionEngineCommand::SelectHistoryEntry {
                entry_id,
                reply: Some((session_id, reply)),
            } = command
            {
                let result = crate::session::SessionCoordinator::navigate_entry(
                    &mut self.agent,
                    &self.transcript,
                    &self.events,
                    &session_id,
                    Navigation::Select(entry_id),
                );
                if result.is_ok() {
                    self.deliveries.discard(&self.model_shells);
                }
                let _ = reply.send(result);
                continue;
            }

            if let Some(session_command) = session_engine_command_as_idle_session_command(&command)
            {
                if let SessionEngineCommand::ViewChild {
                    navigation,
                    anchor_child_session_id,
                } = &command
                {
                    self.child_view
                        .child(navigation.clone(), anchor_child_session_id.as_deref());
                } else if matches!(command, SessionEngineCommand::ViewParent) {
                    self.child_view.parent();
                } else {
                    let dispatch_result = crate::session::SessionCoordinator::dispatch_idle_command(
                        session_command,
                        &mut self.agent,
                        &self.transcript,
                        &self.events,
                        Some(self.config.sessions_dir.as_path()),
                        &self.child_view.live_text,
                    );
                    match dispatch_result {
                        Ok(crate::session::coordinator::IdleDispatch::HistoryNavigated) => {
                            self.deliveries.discard(&self.model_shells);
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let _ =
                                self.events
                                    .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                                        "failed to dispatch session command: {error}"
                                    ))));
                            continue;
                        }
                    }
                }
                continue;
            }

            if let SessionEngineCommand::BackgroundShellCompleted { outcome } = command {
                if self.model_shells.should_deliver(&outcome) {
                    self.commands
                        .prioritize_completion(BackgroundCompletion::Shell(outcome));
                }
                continue;
            }

            if let SessionEngineCommand::BackgroundSubagentCompleted {
                generation,
                launch_revision,
                parent_session_id,
                result,
            } = command
            {
                if let Some(completion) = self.deliveries.subagent(
                    &self.transcript,
                    &self.subagents,
                    &parent_session_id,
                    generation,
                    launch_revision,
                    result,
                ) {
                    self.commands.prioritize_completion(completion);
                }
                continue;
            }

            let mut continuation = None;
            let prompt = match command {
                SessionEngineCommand::ToggleMcpServer(server_name) => {
                    self.mcp.toggle(
                        &self.agent,
                        &self.events,
                        &mut self.config,
                        server_name,
                        applying,
                    );
                    continue;
                }
                SessionEngineCommand::SwarmMessageReady {
                    root_session_id,
                    generation,
                } => {
                    if self.subagents.swarm_generation(&root_session_id) != Some(generation) {
                        continue;
                    }
                    if !self
                        .transcript
                        .lock()
                        .is_ok_and(|recorder| recorder.session_id() == root_session_id)
                    {
                        continue;
                    }
                    let message =
                        match self
                            .subagents
                            .take_member_message(&root_session_id, &root_session_id)
                        {
                            Ok(Some(message)) => message,
                            Ok(None) => continue,
                            Err(error) => {
                                let _ = self.events.send(SessionTransportEvent::Error(
                                    ErrorEvent::new(error.to_string()),
                                ));
                                continue;
                            }
                        };
                    crate::user_content::UserMessageSubmission::new(
                        crate::subagent::generate_message_id(),
                        crate::user_content::UserMessageContent::from(message),
                    )
                }
                SessionEngineCommand::Prompt(prompt) => prompt,
                SessionEngineCommand::RunShell { .. }
                | SessionEngineCommand::CancelShell { .. }
                | SessionEngineCommand::UserShellFinished { .. } => {
                    unreachable!("user shell handled above")
                }
                SessionEngineCommand::SubmitPromptFromHistory {
                    target_entry_id,
                    prompt,
                    reply,
                } => {
                    let session_id = self.peer.client().info().address.session_id;
                    let result = crate::session::SessionCoordinator::navigate_entry(
                        &mut self.agent,
                        &self.transcript,
                        &self.events,
                        &session_id,
                        Navigation::Jump(target_entry_id),
                    );
                    if let Err(error) = result {
                        if let Some(tx) = reply {
                            let _ = tx.send(Err(error));
                        } else {
                            let _ =
                                self.events
                                    .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                                        "failed to navigate session history: {error}"
                                    ))));
                        }
                        continue;
                    }
                    self.deliveries.discard(&self.model_shells);
                    if let Some(tx) = reply {
                        let _ = tx.send(Ok(()));
                    }
                    prompt
                }
                SessionEngineCommand::PeerMessage(message) => {
                    if message.to != self.peer.client().info().address {
                        continue;
                    }
                    let current_session_id =
                        match self.transcript.lock() {
                            Ok(recorder) => recorder.session_id().to_string(),
                            Err(_) => {
                                let _ = self.events.send(SessionTransportEvent::Error(
                                    ErrorEvent::new("transcript recorder poisoned"),
                                ));
                                break;
                            }
                        };
                    if message.to.session_id != current_session_id {
                        continue;
                    }
                    crate::user_content::UserMessageSubmission::new(
                        crate::subagent::generate_message_id(),
                        crate::user_content::UserMessageContent::from(format!(
                            "[Peer message from {}. The source is routing metadata.]\n{}",
                            serde_json::to_string(&message.from).expect("peer address serializes"),
                            message.message,
                        )),
                    )
                }
                SessionEngineCommand::CancelQueuedPrompt(request) => {
                    request.complete(false, &self.events);
                    continue;
                }
                SessionEngineCommand::CancelPrompt(id) => {
                    self.commands.cancel_prompt(id, &self.events);
                    continue;
                }
                SessionEngineCommand::ContinueSession(completion) => {
                    continuation = Some(completion);
                    crate::user_content::UserMessageSubmission::new(
                        "internal-continuation",
                        crate::user_content::UserMessageContent::default(),
                    )
                }
                SessionEngineCommand::BackgroundSubagentCompleted { .. } => {
                    unreachable!("background completion was handled above")
                }
                SessionEngineCommand::BackgroundShellCompleted { .. } => {
                    unreachable!("background shell completion was handled above")
                }
                SessionEngineCommand::IdleRequest { .. }
                | SessionEngineCommand::ConfigUpdate(_)
                | SessionEngineCommand::ShowHistoryTree
                | SessionEngineCommand::Undo
                | SessionEngineCommand::Redo
                | SessionEngineCommand::NavigateHistory { .. }
                | SessionEngineCommand::SelectHistoryEntry { .. }
                | SessionEngineCommand::SetPermissionMode(_)
                | SessionEngineCommand::SetModel(_)
                | SessionEngineCommand::SetExpertAllowedModels { .. }
                | SessionEngineCommand::SetFastMode(_)
                | SessionEngineCommand::ToggleFastMode
                | SessionEngineCommand::SetReasoningEffort(_)
                | SessionEngineCommand::SetFakeClient(_)
                | SessionEngineCommand::RenameSession(_)
                | SessionEngineCommand::ViewChild { .. }
                | SessionEngineCommand::ViewParent => {
                    // Idle commands are handled above via SessionCoordinator.
                    continue;
                }
                SessionEngineCommand::Compact => {
                    let _ = self
                        .events
                        .send(SessionTransportEvent::ManualCompactionStarted);

                    if !self.has_credentials() {
                        self.missing_credentials();
                        continue;
                    }
                    if self.subagents.is_running() {
                        let _ = self.events.send(SessionTransportEvent::Notice(
                            NoticeEvent::info(
                                "Wait for the active subagent to finish before compacting context",
                            )
                            .with_message_id(NoticeId::WaitForSubagentBeforeCompaction),
                        ));
                        let _ = self.events.send(SessionTransportEvent::TurnFinished {
                            outcome: TurnOutcome::Aborted,
                        });
                        continue;
                    }

                    let compact = compaction::run(
                        &mut self.agent,
                        &self.transcript,
                        &self.events,
                        &mut self.commands,
                        &mut self.child_view,
                    );
                    let shutdown = self.mcp.drive(&self.events, compact).await;
                    if shutdown {
                        break;
                    }
                    continue;
                }
                #[cfg(test)]
                SessionEngineCommand::InspectHistory(reply) => {
                    let _ = reply.send(self.agent.history_for_test().to_vec());
                    continue;
                }

                SessionEngineCommand::ResumeSession(prefix) => {
                    if let Err(error) = self.resume(&prefix).await {
                        if error.is::<crate::session::handle::SessionClosed>() {
                            break;
                        }
                        self.report_error(error);
                    }
                    continue;
                }
                SessionEngineCommand::NewSession | SessionEngineCommand::DeleteCurrentSession => {
                    if let Err(error) = self
                        .new_session(matches!(
                            command,
                            SessionEngineCommand::DeleteCurrentSession
                        ))
                        .await
                    {
                        if error.is::<crate::session::handle::SessionClosed>() {
                            break;
                        }
                        self.report_error(error);
                    }
                    continue;
                }
            };
            let _ = self
                .events
                .send(SessionTransportEvent::QueuedPromptAccepted {
                    prompt: prompt.clone(),
                });

            if !self.has_credentials() {
                self.fail_member_messages("route credentials unavailable");
                self.missing_credentials();
                continue;
            }
            match self.run_turn(prompt, continuation).await {
                Ok(std::ops::ControlFlow::Continue(())) => self.commands.finish_turn(),
                Ok(std::ops::ControlFlow::Break(())) => break,
                Err(error) => {
                    self.report_error(error);
                    break;
                }
            }
        }
        drop(self.lease);
        drop(self.commands);
        if let Some(historian) = &self.agent.historian_runtime {
            historian.cancel();
        }
        self.subagents.close_swarm_sessions();
        if let Err(error) = shutdown_shells(&mut self.user_shells, &self.model_shells).await {
            tracing::warn!(%error, "user shell shutdown failed");
        }
        self.subagents.idle().await;
        self.subagents.join_background().await;
        self.mcp.shutdown().await
    }
}
