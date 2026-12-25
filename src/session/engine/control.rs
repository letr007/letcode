//! Session engine command and control scheduling.

use super::*;

/// Backend-private command payload for the session executor.
///
/// This is intentionally crate-private: frontend code submits
/// [`SessionCommand`] through [`SessionEngineIngress`] instead.
#[derive(Debug)]
pub(crate) enum SessionEngineCommand {
    IdleRequest {
        command: SessionCommand,
        reply: tokio::sync::oneshot::Sender<Result<()>>,
    },
    ConfigUpdate(crate::configuration::ConfigUpdate),
    Prompt(crate::user_content::UserMessageSubmission),
    RunShell {
        id: String,
        command: String,
        reply: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    },
    CancelShell {
        id: String,
    },
    UserShellFinished {
        session_id: String,
        id: String,
    },
    SubmitPromptFromHistory {
        target_entry_id: String,
        prompt: crate::user_content::UserMessageSubmission,
        reply: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    },
    CancelQueuedPrompt(PromptWithdrawal),
    CancelPrompt(String),
    PeerMessage(Arc<crate::peer::PeerMessage>),
    BackgroundSubagentCompleted {
        generation: Option<u64>,
        launch_revision: u64,
        parent_session_id: String,
        parent_tool_call_id: Option<String>,
        result: Result<crate::subagent::SubagentRunSummary, String>,
    },
    BackgroundShellCompleted {
        outcome: crate::session::tasks::SessionShellOutcome,
    },
    SwarmMessageReady {
        root_session_id: String,
        generation: u64,
    },
    ContinueSession(BackgroundCompletion),
    Compact,
    ShowHistoryTree,
    SelectHistoryEntry {
        entry_id: String,
        reply: Option<(
            String,
            tokio::sync::oneshot::Sender<Result<Option<crate::user_content::UserMessageContent>>>,
        )>,
    },
    Undo,
    Redo,
    NavigateHistory {
        target_entry_id: String,
    },
    ViewChild {
        navigation: crate::command::ChildNavigation,
        anchor_child_session_id: Option<String>,
    },
    ViewParent,
    SetPermissionMode(crate::permission::PermissionMode),
    SetModel(String),
    SetExpertAllowedModels {
        agent_name: String,
        model_ids: Vec<String>,
        fallback_to_main: Option<bool>,
    },
    ToggleFastMode,
    SetFastMode(Option<crate::fast_mode::FastModeTier>),
    SetReasoningEffort(crate::request_builder::ModelReasoningEffort),
    SetFakeClient(Option<crate::fake::FakeClient>),
    ResumeSession(String),
    RenameSession(String),
    NewSession,
    DeleteCurrentSession,
    ToggleMcpServer(String),
    #[cfg(test)]
    InspectHistory(tokio::sync::oneshot::Sender<Vec<crate::request_builder::HistoryItem>>),
}

impl SessionEngineCommand {
    pub(crate) fn from_session_command(command: SessionCommand) -> Self {
        Self::with_receipt(command, None)
    }

    pub(crate) fn with_receipt(
        command: SessionCommand,
        reply: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    ) -> Self {
        if command.active_turn_disposition() == crate::session::ActiveTurnCommandDisposition::Reject
            && !matches!(command, SessionCommand::SubmitPromptFromHistory { .. })
            && let Some(reply) = reply
        {
            return Self::IdleRequest { command, reply };
        }
        match command {
            SessionCommand::SubmitPrompt(prompt) => Self::Prompt(prompt),
            SessionCommand::RunShell { id, command } => Self::RunShell { id, command, reply },
            SessionCommand::CancelShell { id } => Self::CancelShell { id },
            SessionCommand::SubmitPromptFromHistory {
                target_entry_id,
                prompt,
            } => Self::SubmitPromptFromHistory {
                target_entry_id,
                prompt,
                reply,
            },
            SessionCommand::CancelQueuedPrompt(submission_id) => {
                Self::CancelQueuedPrompt(PromptWithdrawal {
                    submission_id,
                    reply,
                })
            }
            SessionCommand::Compact => Self::Compact,
            SessionCommand::ShowHistoryTree => Self::ShowHistoryTree,
            SessionCommand::Undo => Self::Undo,
            SessionCommand::SelectHistoryEntry { entry_id } => Self::SelectHistoryEntry {
                entry_id,
                reply: None,
            },
            SessionCommand::Redo => Self::Redo,
            SessionCommand::NavigateHistory { target_entry_id } => {
                Self::NavigateHistory { target_entry_id }
            }
            SessionCommand::ViewChild {
                navigation,
                anchor_child_session_id,
            } => Self::ViewChild {
                navigation,
                anchor_child_session_id,
            },
            SessionCommand::ViewParent => Self::ViewParent,
            SessionCommand::SetPermissionMode(mode) => Self::SetPermissionMode(mode),
            SessionCommand::SetModel(model) => Self::SetModel(model),
            SessionCommand::SetExpertAllowedModels {
                agent_name,
                model_ids,
                fallback_to_main,
            } => Self::SetExpertAllowedModels {
                agent_name,
                model_ids,
                fallback_to_main,
            },
            SessionCommand::ToggleFastMode => Self::ToggleFastMode,
            SessionCommand::SetFastMode(tier) => Self::SetFastMode(tier),
            SessionCommand::SetReasoningEffort(effort) => Self::SetReasoningEffort(effort),
            SessionCommand::SetFakeClient(client) => Self::SetFakeClient(client),
            SessionCommand::ResumeSession(session_id) => Self::ResumeSession(session_id),
            SessionCommand::RenameSession(title) => Self::RenameSession(title),
            SessionCommand::NewSession => Self::NewSession,
            SessionCommand::ToggleMcpServer(server_name) => Self::ToggleMcpServer(server_name),
            SessionCommand::Interrupt => unreachable!("interrupt has its own ingress intent"),
        }
    }
}

/// Ordered controls consumed by the session executor.
#[derive(Debug)]
pub(crate) enum SessionEngineControl {
    Command(SessionEngineCommand),
    Interrupt,
    Shutdown,
}

/// Map private session transport commands that the session coordinator owns as idle work.
pub(crate) fn session_engine_command_as_session_command(
    command: &SessionEngineCommand,
) -> Option<crate::session::SessionCommand> {
    match command {
        SessionEngineCommand::IdleRequest { command, .. } => Some(command.clone()),
        SessionEngineCommand::ShowHistoryTree => {
            Some(crate::session::SessionCommand::ShowHistoryTree)
        }
        SessionEngineCommand::Undo => Some(crate::session::SessionCommand::Undo),
        SessionEngineCommand::SelectHistoryEntry { entry_id, .. } => {
            Some(crate::session::SessionCommand::SelectHistoryEntry {
                entry_id: entry_id.clone(),
            })
        }
        SessionEngineCommand::Redo => Some(crate::session::SessionCommand::Redo),
        SessionEngineCommand::NavigateHistory { target_entry_id } => {
            Some(crate::session::SessionCommand::NavigateHistory {
                target_entry_id: target_entry_id.clone(),
            })
        }
        SessionEngineCommand::SetPermissionMode(mode) => {
            Some(crate::session::SessionCommand::SetPermissionMode(*mode))
        }
        SessionEngineCommand::ToggleFastMode => {
            Some(crate::session::SessionCommand::ToggleFastMode)
        }
        SessionEngineCommand::SetFastMode(tier) => {
            Some(crate::session::SessionCommand::SetFastMode(*tier))
        }
        SessionEngineCommand::SetReasoningEffort(effort) => Some(
            crate::session::SessionCommand::SetReasoningEffort(effort.clone()),
        ),
        SessionEngineCommand::SetFakeClient(client) => {
            Some(crate::session::SessionCommand::SetFakeClient(*client))
        }
        SessionEngineCommand::ViewParent => Some(crate::session::SessionCommand::ViewParent),
        SessionEngineCommand::ViewChild {
            navigation,
            anchor_child_session_id,
        } => Some(crate::session::SessionCommand::ViewChild {
            navigation: navigation.clone(),
            anchor_child_session_id: anchor_child_session_id.clone(),
        }),
        SessionEngineCommand::RunShell { id, command, .. } => Some(SessionCommand::RunShell {
            id: id.clone(),
            command: command.clone(),
        }),
        SessionEngineCommand::CancelShell { id } => {
            Some(SessionCommand::CancelShell { id: id.clone() })
        }
        SessionEngineCommand::ConfigUpdate(_)
        | SessionEngineCommand::UserShellFinished { .. }
        | SessionEngineCommand::BackgroundSubagentCompleted { .. }
        | SessionEngineCommand::BackgroundShellCompleted { .. }
        | SessionEngineCommand::ContinueSession(_) => None,
        SessionEngineCommand::Compact => Some(crate::session::SessionCommand::Compact),
        SessionEngineCommand::SetModel(model) => {
            Some(crate::session::SessionCommand::SetModel(model.clone()))
        }
        SessionEngineCommand::SetExpertAllowedModels {
            agent_name,
            model_ids,
            fallback_to_main,
        } => Some(crate::session::SessionCommand::SetExpertAllowedModels {
            agent_name: agent_name.clone(),
            model_ids: model_ids.clone(),
            fallback_to_main: *fallback_to_main,
        }),
        SessionEngineCommand::ResumeSession(session_id) => Some(
            crate::session::SessionCommand::ResumeSession(session_id.clone()),
        ),
        SessionEngineCommand::RenameSession(title) => {
            Some(crate::session::SessionCommand::RenameSession(title.clone()))
        }
        SessionEngineCommand::NewSession | SessionEngineCommand::DeleteCurrentSession => {
            Some(crate::session::SessionCommand::NewSession)
        }
        SessionEngineCommand::ToggleMcpServer(server_name) => Some(
            crate::session::SessionCommand::ToggleMcpServer(server_name.clone()),
        ),
        SessionEngineCommand::CancelQueuedPrompt(request) => Some(
            crate::session::SessionCommand::CancelQueuedPrompt(request.submission_id.clone()),
        ),
        SessionEngineCommand::Prompt(_)
        | SessionEngineCommand::SubmitPromptFromHistory { .. }
        | SessionEngineCommand::CancelPrompt(_)
        | SessionEngineCommand::PeerMessage(_)
        | SessionEngineCommand::SwarmMessageReady { .. } => None,
        #[cfg(test)]
        SessionEngineCommand::InspectHistory(_) => None,
    }
}

pub(crate) fn send_setting_change_failed(
    session_transport_tx: &SessionTransportEventSender,
    command: crate::session::SessionCommand,
    message: impl Into<String>,
) {
    let message = message.into();
    let _ = session_transport_tx.send(SessionTransportEvent::SettingChangeFailed { command });
    let _ = session_transport_tx.send(SessionTransportEvent::Error(ErrorEvent::new(message)));
}

pub(crate) fn session_engine_command_as_idle_session_command(
    command: &SessionEngineCommand,
) -> Option<crate::session::SessionCommand> {
    session_engine_command_as_session_command(command).filter(|command| command.schedule().idle)
}

pub(crate) enum ActiveSessionOperation<T> {
    Interrupted,
    Shutdown,
    Completed(T),
    RunnerEvent(SessionTransportEvent),
    Command(Option<SessionEngineCommand>),
}

pub(crate) fn handle_active_turn_command(
    command: SessionEngineCommand,
    parked_commands: &mut VecDeque<SessionEngineCommand>,
    session_transport_tx: &SessionTransportEventSender,
    transcript: &Arc<StdMutex<TranscriptRecorder>>,
    subagent_runtime: &SubagentPool,
    background_deliveries: &mut std::collections::HashMap<String, BackgroundDelivery>,
    change_notice_sent: &mut bool,
) {
    if let SessionEngineCommand::BackgroundSubagentCompleted {
        generation,
        parent_session_id,
        parent_tool_call_id,
        result,
        ..
    } = &command
    {
        if *generation != subagent_runtime.swarm_generation(parent_session_id) {
            return;
        }
        // Only the model delivery waits for this operation to finish.
        observe_background_subagent_completion(
            transcript,
            subagent_runtime,
            background_deliveries,
            session_transport_tx,
            parent_session_id,
            parent_tool_call_id.clone(),
            result,
        );
        enqueue_deferred_command(parked_commands, command);
        return;
    }

    if let SessionEngineCommand::RenameSession(title) = &command {
        let recorded = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))
            .and_then(|mut recorder| {
                let session_id = recorder.session_id().to_string();
                recorder
                    .record_session_title(title.clone())
                    .map(|()| session_id)
            });
        match recorded {
            Ok(session_id) => {
                let _ = session_transport_tx.send(SessionTransportEvent::SessionTitleUpdated {
                    session_id,
                    title: title.clone(),
                });
            }
            Err(error) => {
                let _ = session_transport_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                    format!("failed to rename session: {error}"),
                )));
            }
        }
        return;
    }

    let disposition = active_disposition(&command);
    match disposition {
        crate::session::ActiveTurnCommandDisposition::Defer => {
            park_active_turn_command(
                parked_commands,
                command,
                session_transport_tx,
                change_notice_sent,
            );
        }
        crate::session::ActiveTurnCommandDisposition::Reject => {
            reject_busy(command, session_transport_tx, false)
        }
        crate::session::ActiveTurnCommandDisposition::QueuePrompt
        | crate::session::ActiveTurnCommandDisposition::Immediate
        | crate::session::ActiveTurnCommandDisposition::Interrupt => {
            unreachable!("active turn command is handled before the deferred fallback")
        }
    }
}

fn active_disposition(
    command: &SessionEngineCommand,
) -> crate::session::ActiveTurnCommandDisposition {
    use crate::session::ActiveTurnCommandDisposition;
    if matches!(
        command,
        SessionEngineCommand::SubmitPromptFromHistory { .. }
    ) {
        return ActiveTurnCommandDisposition::Reject;
    }
    session_engine_command_as_session_command(command)
        .map(|command| command.active_turn_disposition())
        .unwrap_or(ActiveTurnCommandDisposition::Defer)
}

pub(super) fn reject_busy(
    command: SessionEngineCommand,
    events: &SessionTransportEventSender,
    compacting: bool,
) {
    let history = if compacting {
        "history navigation is unavailable during manual compaction"
    } else {
        "history navigation is unavailable while a turn is active"
    };
    let busy = if compacting {
        "Manual compaction is still running"
    } else {
        "Turn still running"
    };
    match command {
        SessionEngineCommand::IdleRequest { reply, .. } => {
            let _ = reply.send(Err(anyhow!(busy)));
        }
        SessionEngineCommand::SubmitPromptFromHistory {
            reply: Some(reply), ..
        } => {
            let _ = reply.send(Err(anyhow!(history)));
        }
        SessionEngineCommand::SelectHistoryEntry {
            reply: Some((_, reply)),
            ..
        } => {
            let _ = reply.send(Err(anyhow!(history)));
        }
        SessionEngineCommand::Undo | SessionEngineCommand::Redo => {
            let notice = NoticeEvent::info(history);
            let _ = events.send(SessionTransportEvent::Notice(if compacting {
                notice
            } else {
                notice.with_message_id(NoticeId::HistoryNavigationUnavailable)
            }));
        }
        SessionEngineCommand::ShowHistoryTree
        | SessionEngineCommand::NavigateHistory { .. }
        | SessionEngineCommand::SelectHistoryEntry { .. }
        | SessionEngineCommand::SubmitPromptFromHistory { .. } => {
            let _ = events.send(SessionTransportEvent::Error(ErrorEvent::new(history)));
        }
        _ => {
            if matches!(command, SessionEngineCommand::Compact) {
                let _ = events.send(SessionTransportEvent::ManualCompactionStarted);
            }
            let notice = NoticeEvent::info(busy);
            let _ = events.send(SessionTransportEvent::Notice(if compacting {
                notice
            } else {
                notice.with_message_id(NoticeId::TurnRunning)
            }));
        }
    }
}

/// Transcript navigation request carried out while compaction is still running.
pub(crate) enum ManualCompactionNavigation {
    ViewChild {
        navigation: crate::command::ChildNavigation,
        anchor_child_session_id: Option<String>,
    },
    ViewParent,
}

pub(crate) enum ManualCompactionOperation<T> {
    Interrupted,
    Shutdown,
    Completed(T),
    Rejected(SessionEngineCommand),
    Withdrawal(PromptWithdrawal, bool),
    /// Serviced while the compaction future stays pinned: reading a transcript
    /// does not touch the agent, so manual compaction no longer has to finish
    /// before the child view can be opened.
    Navigation(ManualCompactionNavigation),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueuedSessionEngineControlSignal {
    NoSignal,
    Interrupt,
    Shutdown,
}

pub(crate) fn enqueue_deferred_command(
    commands: &mut VecDeque<SessionEngineCommand>,
    command: SessionEngineCommand,
) {
    if matches!(command, SessionEngineCommand::CancelPrompt(_)) {
        commands.push_front(command);
        return;
    }
    commands.push_back(command);
}

pub(super) fn cancel_queued_prompt(
    commands: &mut VecDeque<SessionEngineCommand>,
    id: &str,
) -> bool {
    cancel_prompt_before(commands, id, commands.len())
}

fn cancel_prompt_before(
    commands: &mut VecDeque<SessionEngineCommand>,
    id: &str,
    end: usize,
) -> bool {
    let Some(index) = commands.iter().take(end).position(
        |command| matches!(command, SessionEngineCommand::Prompt(prompt) if prompt.id == id),
    ) else {
        return false;
    };
    commands.remove(index);
    true
}

#[derive(Debug)]
pub(crate) struct PromptWithdrawal {
    pub(crate) submission_id: String,
    pub(crate) reply: Option<tokio::sync::oneshot::Sender<Result<()>>>,
}

impl PromptWithdrawal {
    pub(super) fn complete(self, removed: bool, events: &SessionTransportEventSender) {
        let Self {
            submission_id,
            reply,
        } = self;
        if removed {
            let result = events.send(SessionTransportEvent::PromptCancelled { submission_id });
            if let Some(reply) = reply {
                let _ = reply.send(result.map_err(Into::into));
            }
            return;
        }
        let message = format!("Prompt '{submission_id}' is no longer queued");
        if let Some(reply) = reply {
            let _ = reply.send(Err(anyhow!(message)));
        } else {
            let _ = events.send(SessionTransportEvent::Notice(NoticeEvent::new(
                message,
                NoticeKind::RecoverableError,
            )));
        }
    }
}

fn take_queued_withdrawal(
    commands: &mut VecDeque<SessionEngineCommand>,
) -> Option<(PromptWithdrawal, bool)> {
    let index = commands
        .iter()
        .position(|command| matches!(command, SessionEngineCommand::CancelQueuedPrompt(_)))?;
    let SessionEngineCommand::CancelQueuedPrompt(request) = commands.remove(index)? else {
        unreachable!("selected a withdrawal")
    };
    let removed = cancel_prompt_before(commands, &request.submission_id, index);
    Some((request, removed))
}

pub(super) fn discard_queued_peer_messages(commands: &mut VecDeque<SessionEngineCommand>) {
    commands.retain(|command| !matches!(command, SessionEngineCommand::PeerMessage(_)));
}

pub(crate) fn park_active_turn_command(
    parked_commands: &mut VecDeque<SessionEngineCommand>,
    command: SessionEngineCommand,
    session_transport_tx: &SessionTransportEventSender,
    change_notice_sent: &mut bool,
) {
    let first_parked = !*change_notice_sent;
    enqueue_deferred_command(parked_commands, command);
    if first_parked {
        *change_notice_sent = true;
        let _ = session_transport_tx.send(SessionTransportEvent::Notice(
            NoticeEvent::info("Change queued for after the current turn")
                .with_message_id(NoticeId::ChangeQueued),
        ));
    }
}

pub(crate) fn flush_parked_commands(
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
    parked_commands: &mut VecDeque<SessionEngineCommand>,
) {
    std::mem::swap(deferred_commands, parked_commands);
    while let Some(command) = parked_commands.pop_front() {
        enqueue_deferred_command(deferred_commands, command);
    }
}

pub(super) fn retire_queued_commands(
    pending: &mut VecDeque<SessionEngineCommand>,
    incoming: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
) {
    pending.retain(|command| matches!(command, SessionEngineCommand::ConfigUpdate(_)));
    for _ in 0..incoming.len() {
        if let Ok(SessionEngineControl::Command(command @ SessionEngineCommand::ConfigUpdate(_))) =
            incoming.try_recv()
        {
            pending.push_back(command);
        }
    }
}

fn drain_queued_session_controls(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
) -> QueuedSessionEngineControlSignal {
    let mut interrupted = false;
    loop {
        match control_rx.try_recv() {
            Ok(SessionEngineControl::Command(command)) => {
                enqueue_deferred_command(deferred_commands, command)
            }
            Ok(SessionEngineControl::Interrupt) => {
                discard_queued_peer_messages(deferred_commands);
                interrupted = true;
            }
            Ok(SessionEngineControl::Shutdown) | Err(mpsc::error::TryRecvError::Disconnected) => {
                return QueuedSessionEngineControlSignal::Shutdown;
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                return if interrupted {
                    QueuedSessionEngineControlSignal::Interrupt
                } else {
                    QueuedSessionEngineControlSignal::NoSignal
                };
            }
        }
    }
}

#[derive(Debug)]
pub(crate) enum IdleSessionOperation {
    Command(SessionEngineCommand),
    Withdrawal(PromptWithdrawal, bool),
    Interrupt,
}

pub(super) async fn next_ready_session_operation(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
    subagents: &SubagentPool,
    mcp_phase: mcp::Phase,
) -> Option<IdleSessionOperation> {
    loop {
        match next_idle_session_operation(control_rx, deferred_commands).await? {
            IdleSessionOperation::Command(command)
                if mcp_phase == mcp::Phase::Updating
                    || matches!(command, SessionEngineCommand::ToggleMcpServer(_))
                        && (mcp_phase == mcp::Phase::Discovering || subagents.is_running()) =>
            {
                deferred_commands.push_front(command);
            }
            operation => return Some(operation),
        }
        if let Some(index) = deferred_commands.iter().position(|command| {
            matches!(command, SessionEngineCommand::UserShellFinished { .. })
                || session_engine_command_as_session_command(command).is_some_and(|command| {
                    command.active_turn_disposition()
                        == crate::session::ActiveTurnCommandDisposition::Immediate
                })
        }) {
            return deferred_commands
                .remove(index)
                .map(IdleSessionOperation::Command);
        }
        tokio::select! {
            biased;
            control = control_rx.recv() => match control? {
                SessionEngineControl::Command(command) => enqueue_deferred_command(deferred_commands, command),
                SessionEngineControl::Interrupt => {
                    discard_queued_peer_messages(deferred_commands);
                    return Some(IdleSessionOperation::Interrupt);
                }
                SessionEngineControl::Shutdown => return None,
            },
            () = subagents.idle(), if mcp_phase == mcp::Phase::Ready => {}
        }
    }
}

pub(crate) async fn next_idle_session_operation(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
) -> Option<IdleSessionOperation> {
    if deferred_commands.is_empty() {
        match control_rx.recv().await? {
            SessionEngineControl::Command(
                command @ (SessionEngineCommand::PeerMessage(_)
                | SessionEngineCommand::Prompt(_)
                | SessionEngineCommand::ToggleMcpServer(_)),
            ) => {
                enqueue_deferred_command(deferred_commands, command);
            }
            SessionEngineControl::Command(command) => {
                return Some(IdleSessionOperation::Command(command));
            }
            SessionEngineControl::Interrupt => return Some(IdleSessionOperation::Interrupt),
            SessionEngineControl::Shutdown => return None,
        }
    }
    match drain_queued_session_controls(control_rx, deferred_commands) {
        QueuedSessionEngineControlSignal::Shutdown => return None,
        QueuedSessionEngineControlSignal::Interrupt => {
            return Some(IdleSessionOperation::Interrupt);
        }
        QueuedSessionEngineControlSignal::NoSignal => {}
    }
    if !matches!(
        deferred_commands.front(),
        Some(SessionEngineCommand::CancelPrompt(_))
    ) && let Some((request, removed)) = take_queued_withdrawal(deferred_commands)
    {
        return Some(IdleSessionOperation::Withdrawal(request, removed));
    }
    deferred_commands
        .pop_front()
        .map(IdleSessionOperation::Command)
}

#[cfg(test)]
pub(crate) async fn select_active_session_operation<T, F>(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
    operation: Pin<&mut F>,
) -> ActiveSessionOperation<T>
where
    F: Future<Output = T> + ?Sized,
{
    select_active_session_operation_with_events(control_rx, deferred_commands, operation, None)
        .await
}

pub(crate) async fn select_active_session_operation_with_events<T, F>(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
    mut operation: Pin<&mut F>,
    mut runner_event_rx: Option<&mut mpsc::UnboundedReceiver<SessionTransportEvent>>,
) -> ActiveSessionOperation<T>
where
    F: Future<Output = T> + ?Sized,
{
    loop {
        // Keep commands queued while looking through the FIFO stream for an
        // already-arrived interrupt. This retains cancellation priority for a
        // live operation without losing commands that preceded the interrupt.
        match drain_queued_session_controls(control_rx, deferred_commands) {
            QueuedSessionEngineControlSignal::Interrupt => {
                return ActiveSessionOperation::Interrupted;
            }
            QueuedSessionEngineControlSignal::Shutdown => return ActiveSessionOperation::Shutdown,
            QueuedSessionEngineControlSignal::NoSignal => {}
        }

        if let Some(command) = deferred_commands.pop_front() {
            return ActiveSessionOperation::Command(Some(command));
        }

        tokio::select! {
            biased;
            control = control_rx.recv() => match control {
                Some(SessionEngineControl::Interrupt) => {
                    discard_queued_peer_messages(deferred_commands);
                    return match drain_queued_session_controls(control_rx, deferred_commands) {
                        QueuedSessionEngineControlSignal::Shutdown => ActiveSessionOperation::Shutdown,
                        QueuedSessionEngineControlSignal::Interrupt | QueuedSessionEngineControlSignal::NoSignal => {
                            ActiveSessionOperation::Interrupted
                        }
                    };
                }
                Some(SessionEngineControl::Command(command)) => {
                    enqueue_deferred_command(deferred_commands, command)
                }
                Some(SessionEngineControl::Shutdown) | None => {
                    return ActiveSessionOperation::Shutdown;
                }
            },
            event = async {
                match runner_event_rx.as_deref_mut() {
                    Some(receiver) => receiver.recv().await,
                    None => std::future::pending().await,
                }
            } => match event {
                Some(event) => return ActiveSessionOperation::RunnerEvent(event),
                None => runner_event_rx = None,
            },
            result = operation.as_mut() => return ActiveSessionOperation::Completed(result),
        }
    }
}

pub(crate) fn forward_queued_runner_events(
    runner_event_rx: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    session_transport_tx: &SessionTransportEventSender,
) {
    loop {
        match runner_event_rx.try_recv() {
            Ok(SessionTransportEvent::Done) => {}
            Ok(event) => {
                let _ = session_transport_tx.send(event);
            }
            Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected) => {
                break;
            }
        }
    }
}

fn manual_compaction_navigation(
    command: &SessionEngineCommand,
) -> Option<ManualCompactionNavigation> {
    match command {
        SessionEngineCommand::ViewChild {
            navigation,
            anchor_child_session_id,
        } => Some(ManualCompactionNavigation::ViewChild {
            navigation: navigation.clone(),
            anchor_child_session_id: anchor_child_session_id.clone(),
        }),
        SessionEngineCommand::ViewParent => Some(ManualCompactionNavigation::ViewParent),
        _ => None,
    }
}

struct DrainedManualCompactionControls {
    shutdown: bool,
    interrupted: bool,
    navigation: Option<ManualCompactionNavigation>,
}

/// Same FIFO deferral as [`drain_queued_session_controls`], except that queued
/// navigation is returned instead of parked, so a request that arrived before
/// the loop was entered is still serviced during compaction.
fn drain_manual_compaction_controls(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
) -> DrainedManualCompactionControls {
    let mut drained = DrainedManualCompactionControls {
        shutdown: false,
        interrupted: false,
        navigation: None,
    };
    loop {
        match control_rx.try_recv() {
            Ok(SessionEngineControl::Command(command)) => {
                match manual_compaction_navigation(&command) {
                    Some(navigation) if drained.navigation.is_none() => {
                        drained.navigation = Some(navigation)
                    }
                    _ => enqueue_deferred_command(deferred_commands, command),
                }
            }
            Ok(SessionEngineControl::Interrupt) => {
                discard_queued_peer_messages(deferred_commands);
                drained.interrupted = true;
            }
            Ok(SessionEngineControl::Shutdown) | Err(mpsc::error::TryRecvError::Disconnected) => {
                drained.shutdown = true;
                return drained;
            }
            Err(mpsc::error::TryRecvError::Empty) => return drained,
        }
    }
}

pub(crate) async fn select_manual_compaction_operation<T, F>(
    control_rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    deferred_commands: &mut VecDeque<SessionEngineCommand>,
    mut operation: Pin<&mut F>,
) -> ManualCompactionOperation<T>
where
    F: Future<Output = T> + ?Sized,
{
    loop {
        let drained = drain_manual_compaction_controls(control_rx, deferred_commands);
        if drained.shutdown {
            return ManualCompactionOperation::Shutdown;
        }
        if drained.interrupted {
            return ManualCompactionOperation::Interrupted;
        }
        if let Some(navigation) = drained.navigation {
            return ManualCompactionOperation::Navigation(navigation);
        }
        if let Some((request, removed)) = take_queued_withdrawal(deferred_commands) {
            return ManualCompactionOperation::Withdrawal(request, removed);
        }
        if let Some(index) = deferred_commands.iter().position(|command| {
            active_disposition(command) == crate::session::ActiveTurnCommandDisposition::Reject
        }) {
            return ManualCompactionOperation::Rejected(deferred_commands.remove(index).unwrap());
        }

        tokio::select! {
            biased;
            control = control_rx.recv() => match control {
                Some(SessionEngineControl::Command(command)) => {
                    match manual_compaction_navigation(&command) {
                        Some(navigation) => {
                            return ManualCompactionOperation::Navigation(navigation)
                        }
                        None => enqueue_deferred_command(deferred_commands, command),
                    }
                }
                Some(SessionEngineControl::Interrupt) => {
                    discard_queued_peer_messages(deferred_commands);
                    return match drain_queued_session_controls(control_rx, deferred_commands) {
                        QueuedSessionEngineControlSignal::Shutdown => ManualCompactionOperation::Shutdown,
                        QueuedSessionEngineControlSignal::Interrupt | QueuedSessionEngineControlSignal::NoSignal => {
                            ManualCompactionOperation::Interrupted
                        }
                    };
                }
                Some(SessionEngineControl::Shutdown) | None => return ManualCompactionOperation::Shutdown,
            },
            result = operation.as_mut() => return ManualCompactionOperation::Completed(result),
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/session/engine/control/tests.rs"]
mod tests;
