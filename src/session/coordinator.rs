//! Session coordinator: grows into the home for session-owned command execution.
//!
//! Owns idle commands that do not start turns. The TUI still hosts the async
//! control loop and delegates idle work here.

#[cfg(test)]
use std::cell::Cell;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};

use crate::agent::Agent;
use crate::session::child_view::{
    ChildLiveText, project_child_session_view_from_file, project_parent_session_view,
    sessions_dir_from_transcript,
};
use crate::session::command::SessionCommand;
use crate::session::event::{ErrorEvent, NoticeEvent, NoticeId};
use crate::session::restore::{
    apply_prepared_restored_route, apply_restored_permission_mode, apply_restored_reasoning_effort,
    prepare_restored_model_route, restored_messages_from_protocol_frames,
};
use crate::session::runner::SessionTransportEvent;
use crate::session::settings::{apply_permission_mode, apply_reasoning_effort};
use crate::transcript::TranscriptRecorder;

#[derive(Debug)]
struct NavigationError {
    error: anyhow::Error,
    fast_mode_auto_disabled: bool,
}

impl NavigationError {
    fn before_fast_mode_reconciliation(error: anyhow::Error) -> Self {
        Self {
            error,
            fast_mode_auto_disabled: false,
        }
    }
}

impl From<anyhow::Error> for NavigationError {
    fn from(error: anyhow::Error) -> Self {
        Self::before_fast_mode_reconciliation(error)
    }
}
use tokio::sync::mpsc;

/// Outcome of attempting to run a [`SessionCommand`] as idle session work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleDispatch {
    /// Command fully handled (events emitted / agent mutated as needed).
    Handled,
    /// History navigation committed successfully.
    HistoryNavigated,
    /// Command requires turn execution or frontend-private orchestration.
    NotIdle,
}

/// Session-owned coordinator entry point for multi-frontend backends.
#[derive(Debug, Default)]
pub struct SessionCoordinator;

#[cfg(test)]
thread_local! {
    static FAIL_HISTORY_NAVIGATION_COMMIT: Cell<bool> = const { Cell::new(false) };
}

enum NavigationFailure {
    NothingToUndo,
    AtStart,
    TargetUnavailable,
    NothingToRedo,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for NavigationFailure {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl NavigationFailure {
    fn into_notice(self) -> NoticeEvent {
        match self {
            Self::NothingToUndo => NoticeEvent::info("no session history entry to undo")
                .with_message_id(NoticeId::HistoryNothingToUndo),
            Self::AtStart => NoticeEvent::info("already at the start of session history")
                .with_message_id(NoticeId::HistoryAtStart),
            Self::TargetUnavailable => NoticeEvent::info("history target is unavailable")
                .with_message_id(NoticeId::HistoryTargetUnavailable),
            Self::NothingToRedo => NoticeEvent::info("no history entry available to redo")
                .with_message_id(NoticeId::HistoryNothingToRedo),
            Self::Failed(error) => NoticeEvent::info(error.to_string())
                .with_message_id(NoticeId::HistoryNavigationFailed)
                .with_args([("error", error.to_string())]),
        }
    }
}

impl SessionCoordinator {
    /// Execute an idle session command, emitting [`SessionTransportEvent`]s for the
    /// frontend bridge. Returns [`IdleDispatch::NotIdle`] when the command is
    /// outside the current coordinator surface.
    ///
    /// `sessions_dir` is required for child/parent view commands; when `None`,
    /// those commands resolve the directory from the live transcript path.
    pub(crate) fn dispatch_idle_command(
        command: SessionCommand,
        agent: &mut Agent,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        sessions_dir: Option<&Path>,
        live_text: &ChildLiveText,
    ) -> Result<IdleDispatch> {
        Self::dispatch_idle_command_with_history_prepare(
            command,
            agent,
            transcript,
            event_tx,
            sessions_dir,
            live_text,
            |_| Ok(()),
        )
    }

    pub(crate) fn dispatch_idle_command_with_history_prepare<F>(
        command: SessionCommand,
        agent: &mut Agent,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        sessions_dir: Option<&Path>,
        live_text: &ChildLiveText,
        mut prepare_history: F,
    ) -> Result<IdleDispatch>
    where
        F: FnMut(&crate::transcript::transcript_projection::RuntimeRestoreSnapshot) -> Result<()>,
    {
        match command {
            SessionCommand::ShowHistoryTree => {
                let entries = (|| {
                    let recorder = transcript
                        .lock()
                        .map_err(|_| anyhow::anyhow!("transcript recorder poisoned"))?;
                    let records = crate::transcript::read_records(recorder.path())?;
                    Ok::<_, anyhow::Error>(
                        crate::transcript::transcript_projection::project_session_history_tree(
                            &records,
                        ),
                    )
                })();
                match entries {
                    Ok(entries) => {
                        let _ =
                            event_tx.send(SessionTransportEvent::SessionHistoryLoaded { entries });
                    }
                    Err(error) => {
                        let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                            format!("failed to load session history: {error}"),
                        )));
                    }
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::NavigateHistory { target_entry_id } => {
                let navigated = match Self::entry_sequence(&target_entry_id) {
                    Ok(target_sequence) => Self::navigate_history(
                        agent,
                        transcript,
                        event_tx,
                        target_sequence,
                        crate::transcript::HistoryNavigationOperation::Navigate,
                        Vec::new(),
                        &mut prepare_history,
                    ),
                    Err(error) => {
                        let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                            error.to_string(),
                        )));
                        false
                    }
                };
                Ok(if navigated {
                    IdleDispatch::HistoryNavigated
                } else {
                    IdleDispatch::Handled
                })
            }
            SessionCommand::Undo => Ok(
                if Self::navigate_undo(agent, transcript, event_tx, &mut prepare_history) {
                    IdleDispatch::HistoryNavigated
                } else {
                    IdleDispatch::Handled
                },
            ),
            SessionCommand::Redo => Ok(
                if Self::navigate_redo(agent, transcript, event_tx, &mut prepare_history) {
                    IdleDispatch::HistoryNavigated
                } else {
                    IdleDispatch::Handled
                },
            ),
            SessionCommand::SetPermissionMode(mode) => {
                if let Err(error) = apply_permission_mode(agent, transcript, mode) {
                    let message = format!("failed to set permission mode: {error}");
                    let _ = event_tx.send(SessionTransportEvent::SettingChangeFailed {
                        command: SessionCommand::SetPermissionMode(mode),
                    });
                    let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(message)));
                } else {
                    let _ = event_tx.send(SessionTransportEvent::PermissionModeChanged {
                        mode: mode.to_string(),
                    });
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::SetModel(_) | SessionCommand::SetExpertAllowedModels { .. } => {
                Ok(IdleDispatch::NotIdle)
            }
            SessionCommand::SetFastMode(tier) => {
                let Some(fast_mode) = agent.fast_mode() else {
                    let _ = event_tx.send(SessionTransportEvent::Notice(
                        NoticeEvent::info("Fast mode unavailable")
                            .with_message_id(NoticeId::FastModeUnavailable),
                    ));
                    return Ok(IdleDispatch::Handled);
                };
                match fast_mode.set(agent.model(), tier) {
                    Ok(true) => {
                        let _ = event_tx.send(SessionTransportEvent::FastModeChanged {
                            enabled: tier.is_some(),
                        });
                        let _ = event_tx.send(SessionTransportEvent::FastModeTierChanged { tier });
                    }
                    Ok(false) => {
                        let _ = event_tx.send(SessionTransportEvent::Notice(
                            NoticeEvent::info("Fast mode unavailable for current model")
                                .with_message_id(NoticeId::FastModeUnavailableForModel),
                        ));
                    }
                    Err(error) => {
                        let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                            format!("failed to set fast mode: {error}"),
                        )));
                    }
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::ToggleFastMode => {
                let Some(fast_mode) = agent.fast_mode() else {
                    let _ = event_tx.send(SessionTransportEvent::Notice(
                        NoticeEvent::info("Fast mode unavailable")
                            .with_message_id(NoticeId::FastModeUnavailable),
                    ));
                    return Ok(IdleDispatch::Handled);
                };
                match fast_mode.toggle(agent.model()) {
                    Ok(toggle) => {
                        let (enabled, notice) = match toggle {
                            crate::fast_mode::FastModeToggle::Enabled => (true, None),
                            crate::fast_mode::FastModeToggle::Disabled => (false, None),
                            crate::fast_mode::FastModeToggle::Unavailable => {
                                (false, Some("Fast mode unavailable for current model"))
                            }
                        };
                        let _ = event_tx.send(SessionTransportEvent::FastModeChanged { enabled });
                        if let Some(notice) = notice {
                            let _ = event_tx.send(SessionTransportEvent::Notice(
                                NoticeEvent::info(notice)
                                    .with_message_id(NoticeId::FastModeUnavailableForModel),
                            ));
                        }
                    }
                    Err(error) => {
                        let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                            format!("failed to toggle fast mode: {error}"),
                        )));
                    }
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::SetFakeClient(client) => {
                let previous_client = agent.fake_client();
                agent.set_fake_client(client);
                if let Err(error) = transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))
                    .and_then(|mut recorder| {
                        recorder.record_fake_client_changed(previous_client, client)
                    })
                {
                    agent.set_fake_client(previous_client);
                    let _ = event_tx.send(SessionTransportEvent::SettingChangeFailed {
                        command: SessionCommand::SetFakeClient(client),
                    });
                    let _ = event_tx.send(SessionTransportEvent::Notice(NoticeEvent::info(
                        error.to_string(),
                    )));
                } else {
                    let _ = event_tx.send(SessionTransportEvent::FakeClientChanged { client });
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::RenameSession(title) => {
                let (session_id, recorded) = {
                    let mut recorder = transcript
                        .lock()
                        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                    let session_id = recorder.session_id().to_string();
                    (session_id, recorder.record_session_title(title.clone()))
                };
                match recorded {
                    Ok(()) => {
                        let _ = event_tx
                            .send(SessionTransportEvent::SessionTitleUpdated { session_id, title });
                    }
                    Err(error) => {
                        let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(
                            format!("failed to rename session: {error}"),
                        )));
                    }
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::SetReasoningEffort(effort) => {
                if let Err(error) = apply_reasoning_effort(agent, transcript, effort.clone()) {
                    let message = error.to_string();
                    let _ = event_tx.send(SessionTransportEvent::SettingChangeFailed {
                        command: SessionCommand::SetReasoningEffort(effort),
                    });
                    let _ =
                        event_tx.send(SessionTransportEvent::Notice(NoticeEvent::info(message)));
                } else {
                    let _ = event_tx.send(SessionTransportEvent::ReasoningEffortChanged { effort });
                }
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::ViewParent => {
                Self::emit_view_parent(transcript, event_tx, sessions_dir);
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::ViewChild {
                navigation,
                anchor_child_session_id,
            } => {
                let navigation = match navigation {
                    crate::command::ChildNavigation::Toggle => {
                        crate::command::ChildNavigation::First
                    }
                    other => other,
                };
                Self::emit_view_child(
                    transcript,
                    event_tx,
                    sessions_dir,
                    navigation,
                    anchor_child_session_id.as_deref(),
                    live_text,
                );
                Ok(IdleDispatch::Handled)
            }
            SessionCommand::SubmitPrompt(_)
            | SessionCommand::RunShell { .. }
            | SessionCommand::CancelShell { .. }
            | SessionCommand::SubmitPromptFromHistory { .. }
            | SessionCommand::CancelQueuedPrompt(_)
            | SessionCommand::Compact
            | SessionCommand::ResumeSession(_)
            | SessionCommand::NewSession
            | SessionCommand::ToggleMcpServer(_)
            | SessionCommand::Interrupt => Ok(IdleDispatch::NotIdle),
        }
    }

    fn navigate_undo<F>(
        agent: &mut Agent,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        prepare_history: &mut F,
    ) -> bool
    where
        F: FnMut(&crate::transcript::transcript_projection::RuntimeRestoreSnapshot) -> Result<()>,
    {
        let result = (|| -> Result<(u64, Vec<u64>), NavigationFailure> {
            let recorder = transcript
                .lock()
                .map_err(|_| anyhow::anyhow!("transcript recorder poisoned"))?;
            let records = crate::transcript::read_records(recorder.path())?;
            let entries =
                crate::transcript::transcript_projection::project_session_history_tree(&records);
            let navigation =
                crate::transcript::transcript_projection::history_navigation_state(&records);
            let current = match navigation.as_ref() {
                Some(navigation) => navigation.target_sequence,
                None => {
                    let snapshot =
                        crate::transcript::transcript_projection::build_session_context_snapshot(
                            recorder.session_id().to_string(),
                            records.clone(),
                            crate::transcript::transcript_projection::SessionContextCursor {
                                branch_id: recorder.current_context_branch_id().map(str::to_string),
                                leaf_sequence: None,
                            },
                        )?;
                    let visible_sequences = snapshot
                        .records
                        .iter()
                        .map(|record| record.sequence)
                        .collect::<std::collections::BTreeSet<_>>();
                    entries
                        .iter()
                        .rev()
                        .find(|entry| visible_sequences.contains(&entry.sequence))
                        .map(|entry| entry.sequence)
                        .ok_or(NavigationFailure::NothingToUndo)?
                }
            };
            if current == 0 {
                return Err(NavigationFailure::AtStart);
            }
            let mut turn_root = entries
                .iter()
                .find(|entry| entry.sequence == current)
                .ok_or(NavigationFailure::TargetUnavailable)?;
            while turn_root.kind
                != crate::transcript::transcript_projection::SessionHistoryEntryKind::User
            {
                let parent_id = turn_root
                    .parent_id
                    .as_deref()
                    .ok_or(NavigationFailure::TargetUnavailable)?;
                turn_root = entries
                    .iter()
                    .find(|entry| entry.id == parent_id)
                    .ok_or(NavigationFailure::TargetUnavailable)?;
            }
            let target = turn_root
                .parent_id
                .as_deref()
                .map(Self::entry_sequence)
                .transpose()?
                .unwrap_or(0);
            let mut redo_stack = navigation.map_or_else(Vec::new, |state| state.redo_stack.clone());
            redo_stack.push(current);
            Ok((target, redo_stack))
        })();
        match result {
            Ok((target, redo_stack)) => Self::navigate_history(
                agent,
                transcript,
                event_tx,
                target,
                crate::transcript::HistoryNavigationOperation::Undo,
                redo_stack,
                prepare_history,
            ),
            Err(failure) => {
                let _ = event_tx.send(SessionTransportEvent::Notice(failure.into_notice()));
                false
            }
        }
    }

    fn navigate_redo<F>(
        agent: &mut Agent,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        prepare_history: &mut F,
    ) -> bool
    where
        F: FnMut(&crate::transcript::transcript_projection::RuntimeRestoreSnapshot) -> Result<()>,
    {
        let result = (|| -> Result<(u64, Vec<u64>), NavigationFailure> {
            let recorder = transcript
                .lock()
                .map_err(|_| anyhow::anyhow!("transcript recorder poisoned"))?;
            let records = crate::transcript::read_records(recorder.path())?;
            let mut state =
                crate::transcript::transcript_projection::history_navigation_state(&records)
                    .ok_or(NavigationFailure::NothingToRedo)?;
            let target = state
                .redo_stack
                .pop()
                .ok_or(NavigationFailure::NothingToRedo)?;
            // Ensure a corrupt navigation event cannot make redo guess a sibling.
            if target != 0
                && !crate::transcript::transcript_projection::project_session_history_tree(&records)
                    .iter()
                    .any(|entry| entry.sequence == target)
            {
                return Err(NavigationFailure::TargetUnavailable);
            }
            Ok((target, state.redo_stack))
        })();
        match result {
            Ok((target, redo_stack)) => Self::navigate_history(
                agent,
                transcript,
                event_tx,
                target,
                crate::transcript::HistoryNavigationOperation::Redo,
                redo_stack,
                prepare_history,
            ),
            Err(failure) => {
                let _ = event_tx.send(SessionTransportEvent::Notice(failure.into_notice()));
                false
            }
        }
    }

    fn emit_fast_mode_auto_disabled(event_tx: &mpsc::UnboundedSender<SessionTransportEvent>) {
        let _ = event_tx.send(SessionTransportEvent::FastModeChanged { enabled: false });
        let _ = event_tx.send(SessionTransportEvent::Notice(
            NoticeEvent::info("Fast mode auto-disabled: current model is unavailable")
                .with_message_id(NoticeId::FastModeAutoDisabled),
        ));
    }

    fn entry_sequence(entry_id: &str) -> Result<u64> {
        entry_id
            .strip_prefix("entry-")
            .ok_or_else(|| anyhow::anyhow!("invalid history entry id '{entry_id}'"))?
            .parse()
            .map_err(Into::into)
    }

    fn navigate_history<F>(
        agent: &mut Agent,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        target_sequence: u64,
        operation: crate::transcript::HistoryNavigationOperation,
        redo_stack: Vec<u64>,
        prepare_history: &mut F,
    ) -> bool
    where
        F: FnMut(&crate::transcript::transcript_projection::RuntimeRestoreSnapshot) -> Result<()>,
    {
        let result = (|| -> std::result::Result<_, NavigationError> {
            let mut recorder = transcript
                .lock()
                .map_err(|_| anyhow::anyhow!("transcript recorder poisoned"))?;
            let records = crate::transcript::read_records(recorder.path())?;
            let entries =
                crate::transcript::transcript_projection::project_session_history_tree(&records);
            let parent_branch_id = if target_sequence == 0 {
                crate::transcript::ROOT_CONTEXT_BRANCH_ID.into()
            } else {
                entries
                    .iter()
                    .find(|entry| entry.sequence == target_sequence)
                    .map(|entry| entry.branch_id.clone())
                    .ok_or_else(|| {
                        anyhow::anyhow!("history target {target_sequence} is unavailable")
                    })?
            };
            let branch_sequence = records
                .iter()
                .map(|record| record.sequence)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("transcript sequence overflow"))?;
            let branch_id = format!("history-{branch_sequence}");
            let mut candidate_records = records.clone();
            for (offset, event) in [
                crate::transcript::TranscriptEvent::ContextBranchCreated {
                    branch_id: branch_id.clone(),
                    parent_branch_id: parent_branch_id.clone(),
                    base_sequence: target_sequence,
                    label: None,
                },
                crate::transcript::TranscriptEvent::ContextCheckout {
                    branch_id: branch_id.clone(),
                    leaf_sequence: target_sequence,
                },
                crate::transcript::TranscriptEvent::HistoryNavigation {
                    operation,
                    target_sequence,
                    redo_stack: redo_stack.clone(),
                    redo_target_sequence: None,
                },
            ]
            .into_iter()
            .enumerate()
            {
                candidate_records.push(crate::transcript::TranscriptRecord {
                    session_id: recorder.session_id().to_string(),
                    sequence: branch_sequence + offset as u64,
                    timestamp_ms: 0,
                    context_branch_id: None,
                    event,
                });
            }
            let sessions_dir = recorder
                .path()
                .parent()
                .ok_or_else(|| anyhow::anyhow!("transcript path has no parent directory"))?;
            let resolved =
                crate::transcript::transcript_projection::project_runtime_restore_snapshot(
                    recorder.session_id().to_string(),
                    candidate_records.clone(),
                    crate::transcript::transcript_projection::SessionContextCursor {
                        branch_id: Some(branch_id.clone()),
                        leaf_sequence: None,
                    },
                    &[],
                )?;
            let children =
                crate::transcript::list_child_sessions_for_parent(sessions_dir, &resolved.records);
            let snapshot =
                crate::transcript::transcript_projection::project_runtime_restore_snapshot(
                    recorder.session_id().to_string(),
                    candidate_records,
                    crate::transcript::transcript_projection::SessionContextCursor {
                        branch_id: Some(branch_id.clone()),
                        leaf_sequence: None,
                    },
                    &children,
                )?;
            let runtime_context =
                crate::runtime_context::RuntimeActiveContext::try_from(&snapshot.snapshot)?;
            prepare_history(&snapshot)?;
            let runtime_snapshot =
                agent.validate_runtime_snapshot_restore(snapshot.snapshot.clone())?;
            let protocol_frames = runtime_snapshot.active_protocol_frames();
            let route = prepare_restored_model_route(agent, snapshot.latest_model.as_deref(), None);
            let fast_mode_model = route
                .as_ref()
                .map_or_else(|| agent.model(), |route| route.target_model());
            let prepared_fast_mode_disable = agent
                .prepare_fast_mode_auto_disable(fast_mode_model)
                .map_err(|error| NavigationError {
                    error,
                    fast_mode_auto_disabled: false,
                })?;
            let fast_mode_auto_disabled = prepared_fast_mode_disable.is_some();
            #[cfg(test)]
            if FAIL_HISTORY_NAVIGATION_COMMIT.with(|fail| fail.replace(false)) {
                return Err(NavigationError {
                    error: anyhow::anyhow!("injected history navigation commit failure"),
                    fast_mode_auto_disabled: false,
                });
            }
            recorder.preflight_history_navigation_transaction(
                branch_id.clone(),
                parent_branch_id.clone(),
                target_sequence,
                operation,
                redo_stack.clone(),
            )?;
            if let Some(prepared_fast_mode_disable) = prepared_fast_mode_disable {
                prepared_fast_mode_disable.commit();
            }
            recorder
                .record_history_navigation_transaction(
                    branch_id.clone(),
                    parent_branch_id,
                    target_sequence,
                    operation,
                    redo_stack,
                )
                .map_err(|error| NavigationError {
                    error,
                    fast_mode_auto_disabled,
                })?;
            crate::transcript::sync_recorder_branch(&mut recorder, &branch_id);
            Ok((
                snapshot,
                runtime_context,
                protocol_frames,
                runtime_snapshot,
                route,
                fast_mode_auto_disabled,
            ))
        })();
        match result {
            Ok((
                snapshot,
                runtime_context,
                protocol_frames,
                runtime_snapshot,
                route,
                fast_mode_auto_disabled,
            )) => {
                agent.clear_session_reasoning_efforts();
                apply_prepared_restored_route(agent, route);
                let restored_permission_mode = snapshot.latest_permission_mode.is_some();
                apply_restored_permission_mode(agent, snapshot.latest_permission_mode.as_deref());
                let reasoning_notice = apply_restored_reasoning_effort(agent, &snapshot.records);
                agent.install_validated_runtime_snapshot(runtime_snapshot);
                agent.restore_turn_sequence(snapshot.max_turn_id);
                if fast_mode_auto_disabled {
                    Self::emit_fast_mode_auto_disabled(event_tx);
                }
                if let Some(message) = reasoning_notice {
                    let _ =
                        event_tx.send(SessionTransportEvent::Notice(NoticeEvent::info(message)));
                }
                let expert_models = crate::delegation::supported_agent_names()
                    .filter_map(|name| {
                        let template = crate::agent::AgentTemplate::from_name(name)?;
                        let route = crate::agent::AgentFactory::resolve_subagent_route(
                            agent, &template, None, false,
                        )
                        .ok()?;
                        Some((name.to_string(), route.display_name()))
                    })
                    .collect();
                // Navigating can install a recorded permission mode, and that mode
                // may differ from the one this process runs with. Frontends build
                // their navigation report from `SessionResumed`, so the mode is
                // announced before it, exactly as resuming a session does —
                // otherwise a client would show the pre-navigation mode until the
                // next edit. A session that recorded no mode keeps the live one.
                if restored_permission_mode {
                    let _ = event_tx.send(SessionTransportEvent::PermissionModeChanged {
                        mode: agent.permission_mode().to_string(),
                    });
                }
                let _ = event_tx.send(SessionTransportEvent::SessionResumed {
                    session_id: snapshot.session_id,
                    branch_id: snapshot.branch_id,
                    messages: restored_messages_from_protocol_frames(&protocol_frames),
                    records: snapshot.records,
                    model_id: Some(agent.route_display_name()),
                    token_usage: None,
                    runtime_context,
                    expert_models,
                });
                if let Some(effort) = agent.reasoning_effort() {
                    let _ = event_tx.send(SessionTransportEvent::ReasoningEffortChanged { effort });
                }
                true
            }
            Err(error) => {
                if error.fast_mode_auto_disabled {
                    Self::emit_fast_mode_auto_disabled(event_tx);
                }
                let message = format!("failed to navigate session history: {}", error.error);
                let event = if error.fast_mode_auto_disabled {
                    SessionTransportEvent::Error(ErrorEvent::new(message))
                } else {
                    match operation {
                        crate::transcript::HistoryNavigationOperation::Undo
                        | crate::transcript::HistoryNavigationOperation::Redo => {
                            SessionTransportEvent::Notice(
                                NoticeEvent::info(message)
                                    .with_message_id(NoticeId::HistoryNavigationFailed)
                                    .with_args([("error", error.error.to_string())]),
                            )
                        }
                        crate::transcript::HistoryNavigationOperation::Navigate => {
                            SessionTransportEvent::Error(ErrorEvent::new(message))
                        }
                    }
                };
                let _ = event_tx.send(event);
                false
            }
        }
    }

    /// Emit parent transcript view events without requiring a mutable agent.
    ///
    /// Safe to call while a turn holds `&mut Agent` (navigation-only path).
    pub(crate) fn emit_view_parent(
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        sessions_dir: Option<&Path>,
    ) {
        let dir = match sessions_dir.map(Path::to_path_buf) {
            Some(dir) => Ok(dir),
            None => sessions_dir_from_transcript(transcript),
        };
        match dir.and_then(|dir| project_parent_session_view(transcript, dir)) {
            Ok(projected) => {
                let snapshot = projected.snapshot;
                let _ = event_tx.send(SessionTransportEvent::ParentSessionViewed {
                    session_id: snapshot.session_id,
                    branch_id: snapshot.branch_id,
                    records: snapshot.records,
                    model_id: snapshot.latest_model,
                    token_usage: None,
                    runtime_context: projected.runtime_context,
                });
            }
            Err(error) => {
                let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                    "failed to view parent transcript: {error}"
                ))));
            }
        }
    }

    /// Emit child transcript view events without requiring a mutable agent.
    ///
    /// Safe to call while a turn holds `&mut Agent` (navigation-only path).
    /// Returns the selected child session id when a child view was emitted.
    pub(crate) fn emit_view_child(
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        event_tx: &mpsc::UnboundedSender<SessionTransportEvent>,
        sessions_dir: Option<&Path>,
        navigation: crate::command::ChildNavigation,
        anchor_child_session_id: Option<&str>,
        live_text: &ChildLiveText,
    ) -> Option<String> {
        let dir = match sessions_dir.map(Path::to_path_buf) {
            Some(dir) => Ok(dir),
            None => sessions_dir_from_transcript(transcript),
        };
        match dir.and_then(|dir| {
            let parent_session_id = transcript
                .lock()
                .map_err(|_| anyhow::anyhow!("transcript recorder poisoned"))?
                .session_id()
                .to_string();
            project_child_session_view_from_file(
                dir,
                parent_session_id,
                navigation,
                anchor_child_session_id,
                live_text,
            )
        }) {
            Ok(None) => {
                let _ = event_tx.send(SessionTransportEvent::Notice(
                    NoticeEvent::info("No child subagent transcripts for this session")
                        .with_message_id(NoticeId::NoChildTranscripts),
                ));
                None
            }
            Ok(Some(view)) => {
                let child_session_id = view.child_session_id.clone();
                let _ = event_tx.send(SessionTransportEvent::ChildSessionViewed {
                    parent_session_id: view.parent_session_id,
                    child_session_id: view.child_session_id,
                    agent_name: view.agent_name,
                    index: view.index,
                    total: view.total,
                    pool_ordinal: view.pool_ordinal,
                    records: view.records,
                    runtime_context: view.runtime_context,
                    in_progress_assistant_text: view.in_progress_assistant_text,
                });
                Some(child_session_id)
            }
            Err(error) => {
                let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                    "failed to view child transcript: {error}"
                ))));
                None
            }
        }
    }

    /// Whether this command is currently handled as idle work by the coordinator.
    #[cfg(test)]
    pub fn is_idle_command(command: &SessionCommand) -> bool {
        command.schedule().idle
    }

    /// Exhaustive ownership table for migration tracking.
    #[cfg(test)]
    pub fn ownership(command: &SessionCommand) -> CommandOwnership {
        match command {
            SessionCommand::ShowHistoryTree
            | SessionCommand::Undo
            | SessionCommand::Redo
            | SessionCommand::NavigateHistory { .. }
            | SessionCommand::SetPermissionMode(_)
            | SessionCommand::ToggleFastMode
            | SessionCommand::SetFastMode(_)
            | SessionCommand::SetReasoningEffort(_)
            | SessionCommand::SetFakeClient(_)
            | SessionCommand::ViewParent
            | SessionCommand::ViewChild { .. }
            | SessionCommand::RenameSession(_) => CommandOwnership::IdleCoordinator,
            SessionCommand::SubmitPrompt(_)
            | SessionCommand::RunShell { .. }
            | SessionCommand::CancelShell { .. }
            | SessionCommand::SubmitPromptFromHistory { .. }
            | SessionCommand::CancelQueuedPrompt(_)
            | SessionCommand::Compact
            | SessionCommand::SetModel(_)
            | SessionCommand::SetExpertAllowedModels { .. }
            | SessionCommand::ResumeSession(_)
            | SessionCommand::NewSession
            | SessionCommand::ToggleMcpServer(_)
            | SessionCommand::Interrupt => CommandOwnership::FrontendHosted,
        }
    }
}

/// Where a [`SessionCommand`] is executed today.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOwnership {
    /// Fully handled by [`SessionCoordinator::dispatch_idle_command`].
    IdleCoordinator,
    /// Still executed by the session executor loop and/or CLI-specific paths.
    FrontendHosted,
}

#[cfg(test)]
#[path = "../../tests/internal/session/coordinator/integration_tests.rs"]
mod integration_tests;
