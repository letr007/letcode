//! Session engine command and control scheduling.

use super::*;
use std::collections::VecDeque;

#[derive(Debug)]
pub(crate) enum SessionEngineCommand {
    Request(SessionCommand),
    IdleRequest {
        command: SessionCommand,
        reply: tokio::sync::oneshot::Sender<Result<()>>,
    },
    ConfigUpdate(crate::configuration::ConfigUpdate),
    RunShell {
        id: String,
        command: String,
        reply: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    },
    UserShellFinished {
        session_id: String,
        id: String,
    },
    SubmitPromptFromHistory {
        target_entry_id: String,
        prompt: crate::projection::user_content::UserMessageSubmission,
        reply: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    },
    CancelQueuedPrompt(PromptWithdrawal),
    CancelPrompt(String),
    CancelManualCompaction,
    PeerMessage(Arc<crate::session::peer::PeerMessage>),
    BackgroundSubagentCompleted {
        generation: Option<u64>,
        launch_revision: u64,
        parent_session_id: String,
        result: Result<crate::session::subagent::SubagentRunSummary, String>,
    },
    BackgroundShellCompleted {
        outcome: crate::session::tasks::SessionShellOutcome,
    },
    SwarmMessageReady {
        root_session_id: String,
        generation: u64,
    },
    ContinueSession(BackgroundCompletion),
    SelectHistoryEntry {
        session_id: String,
        entry_id: String,
        reply: tokio::sync::oneshot::Sender<
            Result<Option<crate::projection::user_content::UserMessageContent>>,
        >,
    },
    DeleteCurrentSession,
    #[cfg(test)]
    InspectHistory(tokio::sync::oneshot::Sender<Vec<crate::agent::request_builder::HistoryItem>>),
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
            SessionCommand::RunShell { id, command } => Self::RunShell { id, command, reply },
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
            command => Self::Request(command),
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

pub(crate) fn send_setting_change_failed(
    session_transport_tx: &SessionTransportEventSender,
    command: crate::session::SessionCommand,
    message: impl Into<String>,
) {
    let message = message.into();
    let _ = session_transport_tx.send(SessionTransportEvent::SettingChangeFailed { command });
    let _ = session_transport_tx.send(SessionTransportEvent::Error(ErrorEvent::new(message)));
}

pub(super) enum ActiveSessionOperation<T> {
    Interrupted,
    Shutdown,
    Completed(T),
    RunnerEvent(SessionTransportEvent),
    Command(SessionEngineCommand),
}

pub(super) fn rename_during_turn(
    transcript: &Arc<StdMutex<TranscriptRecorder>>,
    session_transport_tx: &SessionTransportEventSender,
    title: String,
) {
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
            let _ = session_transport_tx
                .send(SessionTransportEvent::SessionTitleUpdated { session_id, title });
        }
        Err(error) => {
            let _ = session_transport_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                format!("failed to rename session: {error}"),
            )));
        }
    }
}

fn active_disposition(
    command: &SessionEngineCommand,
) -> crate::session::ActiveTurnCommandDisposition {
    use crate::session::ActiveTurnCommandDisposition;
    match command {
        SessionEngineCommand::Request(request)
        | SessionEngineCommand::IdleRequest {
            command: request, ..
        } => request.active_turn_disposition(),
        SessionEngineCommand::SubmitPromptFromHistory { .. }
        | SessionEngineCommand::SelectHistoryEntry { .. }
        | SessionEngineCommand::DeleteCurrentSession => ActiveTurnCommandDisposition::Reject,
        SessionEngineCommand::RunShell { .. }
        | SessionEngineCommand::CancelQueuedPrompt(_)
        | SessionEngineCommand::UserShellFinished { .. } => ActiveTurnCommandDisposition::Immediate,
        _ => ActiveTurnCommandDisposition::Defer,
    }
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
        SessionEngineCommand::SelectHistoryEntry { reply, .. } => {
            let _ = reply.send(Err(anyhow!(history)));
        }
        SessionEngineCommand::Request(SessionCommand::Undo | SessionCommand::Redo) => {
            let notice = NoticeEvent::info(history);
            let reason = if compacting {
                NoticeId::HistoryDuringCompaction
            } else {
                NoticeId::HistoryNavigationUnavailable
            };
            let _ = events.send(SessionTransportEvent::Notice(
                notice.with_message_id(reason),
            ));
        }
        SessionEngineCommand::Request(
            SessionCommand::ShowHistoryTree
            | SessionCommand::NavigateHistory { .. }
            | SessionCommand::SelectHistoryEntry { .. },
        )
        | SessionEngineCommand::SubmitPromptFromHistory { .. } => {
            let _ = events.send(SessionTransportEvent::Error(ErrorEvent::new(history)));
        }
        _ => {
            if matches!(
                command,
                SessionEngineCommand::Request(SessionCommand::Compact)
            ) {
                let _ = events.send(SessionTransportEvent::ManualCompactionStarted);
            }
            let notice = NoticeEvent::info(busy);
            let reason = if compacting {
                NoticeId::CompactionRunning
            } else {
                NoticeId::TurnRunning
            };
            let _ = events.send(SessionTransportEvent::Notice(
                notice.with_message_id(reason),
            ));
        }
    }
}

/// Transcript navigation request carried out while compaction is still running.
pub(super) enum ManualCompactionNavigation {
    ViewChild {
        navigation: crate::session::ChildNavigation,
        anchor_child_session_id: Option<String>,
    },
    ViewParent,
}

pub(super) enum ManualCompactionOperation<T> {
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
enum ControlSignal {
    NoSignal,
    Interrupt,
    Shutdown,
}

fn cancel_prompt_before(
    commands: &mut VecDeque<SessionEngineCommand>,
    id: &str,
    end: usize,
) -> bool {
    let Some(index) = commands.iter().take(end).position(
        |command| matches!(command, SessionEngineCommand::Request(SessionCommand::SubmitPrompt(prompt)) if prompt.id == id),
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

#[derive(Debug)]
pub(super) enum IdleSessionOperation {
    Command(SessionEngineCommand),
    Withdrawal(PromptWithdrawal, bool),
    Interrupt,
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

pub(super) struct CommandQueue {
    incoming: mpsc::UnboundedReceiver<SessionEngineControl>,
    pending: VecDeque<SessionEngineCommand>,
    parked: VecDeque<SessionEngineCommand>,
    change_notice_sent: bool,
}

impl CommandQueue {
    pub(super) fn new(incoming: mpsc::UnboundedReceiver<SessionEngineControl>) -> Self {
        Self {
            incoming,
            pending: VecDeque::new(),
            parked: VecDeque::new(),
            change_notice_sent: false,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.parked.is_empty()
    }

    pub(super) fn input_waiting(&self) -> bool {
        self.parked.iter().any(|command| {
            matches!(
                command,
                SessionEngineCommand::Request(SessionCommand::SubmitPrompt(_))
                    | SessionEngineCommand::PeerMessage(_)
            )
        })
    }

    pub(super) fn prioritize_completion(&mut self, completion: BackgroundCompletion) {
        self.pending
            .push_front(SessionEngineCommand::ContinueSession(completion));
    }

    fn enqueue(&mut self, command: SessionEngineCommand) {
        if matches!(command, SessionEngineCommand::CancelPrompt(_)) {
            self.pending.push_front(command);
        } else {
            self.pending.push_back(command);
        }
    }

    fn discard_peer_messages(&mut self) {
        for commands in [&mut self.parked, &mut self.pending] {
            commands.retain(|command| !matches!(command, SessionEngineCommand::PeerMessage(_)));
        }
    }

    pub(super) fn cancel_prompt(&mut self, id: String, events: &SessionTransportEventSender) {
        for commands in [&mut self.parked, &mut self.pending] {
            let end = commands.len();
            if cancel_prompt_before(commands, &id, end) {
                let _ = events.send(SessionTransportEvent::PromptCancelled { submission_id: id });
                break;
            }
        }
    }

    pub(super) fn handle_active(
        &mut self,
        command: SessionEngineCommand,
        events: &SessionTransportEventSender,
    ) {
        match command {
            SessionEngineCommand::CancelManualCompaction => {}
            SessionEngineCommand::ConfigUpdate(_)
            | SessionEngineCommand::SwarmMessageReady { .. }
            | SessionEngineCommand::Request(SessionCommand::SubmitPrompt(_))
            | SessionEngineCommand::PeerMessage(_) => self.parked.push_back(command),
            SessionEngineCommand::CancelQueuedPrompt(request) => {
                let end = self.parked.len();
                let removed = cancel_prompt_before(&mut self.parked, &request.submission_id, end);
                request.complete(removed, events);
            }
            _ => match active_disposition(&command) {
                crate::session::ActiveTurnCommandDisposition::Defer => {
                    self.parked.push_back(command);
                    if !self.change_notice_sent {
                        self.change_notice_sent = true;
                        let _ = events.send(SessionTransportEvent::Notice(
                            NoticeEvent::info("Change queued for after the current turn")
                                .with_message_id(NoticeId::ChangeQueued),
                        ));
                    }
                }
                crate::session::ActiveTurnCommandDisposition::Reject => {
                    reject_busy(command, events, false)
                }
                _ => unreachable!("immediate commands are handled by the turn"),
            },
        }
    }

    pub(super) fn finish_turn(&mut self) {
        std::mem::swap(&mut self.pending, &mut self.parked);
        while let Some(command) = self.parked.pop_front() {
            self.enqueue(command);
        }
        self.change_notice_sent = false;
    }

    pub(super) fn retire_session(&mut self) {
        self.pending
            .retain(|command| matches!(command, SessionEngineCommand::ConfigUpdate(_)));
        for _ in 0..self.incoming.len() {
            if let Ok(SessionEngineControl::Command(
                command @ SessionEngineCommand::ConfigUpdate(_),
            )) = self.incoming.try_recv()
            {
                self.pending.push_back(command);
            }
        }
    }

    fn drain(&mut self, mut received: Option<SessionEngineControl>) -> ControlSignal {
        let mut signal = ControlSignal::NoSignal;
        loop {
            let next = match received.take() {
                Some(control) => Ok(control),
                None => self.incoming.try_recv(),
            };
            match next {
                Ok(SessionEngineControl::Command(command)) => self.enqueue(command),
                Ok(SessionEngineControl::Interrupt) => {
                    self.discard_peer_messages();
                    signal = ControlSignal::Interrupt;
                }
                Ok(SessionEngineControl::Shutdown)
                | Err(mpsc::error::TryRecvError::Disconnected) => {
                    return ControlSignal::Shutdown;
                }
                Err(mpsc::error::TryRecvError::Empty) => return signal,
            }
        }
    }

    pub(super) async fn next_ready(
        &mut self,
        subagents: &SubagentPool,
        mcp_phase: mcp::Phase,
    ) -> Option<IdleSessionOperation> {
        loop {
            match self.next_idle().await? {
                IdleSessionOperation::Command(command)
                    if mcp_phase == mcp::Phase::Updating
                        || matches!(
                            command,
                            SessionEngineCommand::Request(SessionCommand::ToggleMcpServer(_))
                        ) && (mcp_phase == mcp::Phase::Discovering
                            || subagents.is_running()) =>
                {
                    self.pending.push_front(command);
                }
                operation => return Some(operation),
            }
            if let Some(index) = self.pending.iter().position(|command| {
                active_disposition(command)
                    == crate::session::ActiveTurnCommandDisposition::Immediate
            }) {
                return self
                    .pending
                    .remove(index)
                    .map(IdleSessionOperation::Command);
            }
            tokio::select! {
                biased;
                control = self.incoming.recv() => match control? {
                    SessionEngineControl::Command(command) => self.enqueue(command),
                    SessionEngineControl::Interrupt => {
                        self.discard_peer_messages();
                        return Some(IdleSessionOperation::Interrupt);
                    }
                    SessionEngineControl::Shutdown => return None,
                },
                () = subagents.idle(), if mcp_phase == mcp::Phase::Ready => {}
            }
        }
    }

    async fn next_idle(&mut self) -> Option<IdleSessionOperation> {
        if self.pending.is_empty() {
            match self.incoming.recv().await? {
                SessionEngineControl::Command(
                    command @ (SessionEngineCommand::PeerMessage(_)
                    | SessionEngineCommand::Request(
                        SessionCommand::SubmitPrompt(_) | SessionCommand::ToggleMcpServer(_),
                    )),
                ) => {
                    self.enqueue(command);
                }
                SessionEngineControl::Command(command) => {
                    return Some(IdleSessionOperation::Command(command));
                }
                SessionEngineControl::Interrupt => return Some(IdleSessionOperation::Interrupt),
                SessionEngineControl::Shutdown => return None,
            }
        }
        match self.drain(None) {
            ControlSignal::Shutdown => return None,
            ControlSignal::Interrupt => {
                return Some(IdleSessionOperation::Interrupt);
            }
            ControlSignal::NoSignal => {}
        }
        if !matches!(
            self.pending.front(),
            Some(SessionEngineCommand::CancelPrompt(_))
        ) && let Some((request, removed)) = take_queued_withdrawal(&mut self.pending)
        {
            return Some(IdleSessionOperation::Withdrawal(request, removed));
        }
        self.pending.pop_front().map(IdleSessionOperation::Command)
    }

    pub(super) async fn next_active<T, F>(
        &mut self,
        mut operation: Pin<&mut F>,
        mut runner_event_rx: Option<&mut mpsc::UnboundedReceiver<SessionTransportEvent>>,
    ) -> ActiveSessionOperation<T>
    where
        F: Future<Output = T> + ?Sized,
    {
        let mut received = None;
        loop {
            // Keep commands queued while looking through the FIFO stream for an
            // already-arrived interrupt. This retains cancellation priority for a
            // live operation without losing commands that preceded the interrupt.
            match self.drain(received.take()) {
                ControlSignal::Interrupt => {
                    return ActiveSessionOperation::Interrupted;
                }
                ControlSignal::Shutdown => return ActiveSessionOperation::Shutdown,
                ControlSignal::NoSignal => {}
            }

            if let Some(command) = self.pending.pop_front() {
                return ActiveSessionOperation::Command(command);
            }

            tokio::select! {
                biased;
                control = self.incoming.recv() => match control {
                    Some(control) => received = Some(control),
                    None => return ActiveSessionOperation::Shutdown,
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

    pub(super) async fn next_compaction<T, F>(
        &mut self,
        mut operation: Pin<&mut F>,
    ) -> ManualCompactionOperation<T>
    where
        F: Future<Output = T> + ?Sized,
    {
        let mut received = None;
        loop {
            match self.drain(received.take()) {
                ControlSignal::Shutdown => {
                    return ManualCompactionOperation::Shutdown;
                }
                ControlSignal::Interrupt => {
                    return ManualCompactionOperation::Interrupted;
                }
                ControlSignal::NoSignal => {}
            }
            if let Some(index) = self.pending.iter().position(|command| {
                matches!(
                    command,
                    SessionEngineCommand::Request(
                        SessionCommand::ViewChild { .. } | SessionCommand::ViewParent
                    ) | SessionEngineCommand::CancelQueuedPrompt(_)
                        | SessionEngineCommand::CancelManualCompaction
                ) || active_disposition(command)
                    == crate::session::ActiveTurnCommandDisposition::Reject
            }) {
                return match self.pending.remove(index).unwrap() {
                    SessionEngineCommand::CancelManualCompaction => {
                        ManualCompactionOperation::Interrupted
                    }
                    SessionEngineCommand::Request(SessionCommand::ViewChild {
                        navigation,
                        anchor_child_session_id,
                    }) => ManualCompactionOperation::Navigation(
                        ManualCompactionNavigation::ViewChild {
                            navigation,
                            anchor_child_session_id,
                        },
                    ),
                    SessionEngineCommand::Request(SessionCommand::ViewParent) => {
                        ManualCompactionOperation::Navigation(
                            ManualCompactionNavigation::ViewParent,
                        )
                    }
                    SessionEngineCommand::CancelQueuedPrompt(request) => {
                        let removed =
                            cancel_prompt_before(&mut self.pending, &request.submission_id, index);
                        ManualCompactionOperation::Withdrawal(request, removed)
                    }
                    command => ManualCompactionOperation::Rejected(command),
                };
            }

            tokio::select! {
                biased;
                control = self.incoming.recv() => match control {
                    Some(control) => received = Some(control),
                    None => return ManualCompactionOperation::Shutdown,
                },
                result = operation.as_mut() => return ManualCompactionOperation::Completed(result),
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/session/engine/control/control_tests.rs"]
mod tests;
