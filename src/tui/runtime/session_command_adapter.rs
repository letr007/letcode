//! TUI adapter that applies frontend-neutral [`SessionCommand`]s to the
//! session-owned engine ingress.
//!
//! This adapter keeps TUI-only view normalization out of the public engine
//! surface while preserving the staged session-engine migration.

use anyhow::{Result, bail};

use crate::session::{
    ActiveTurnCommandDisposition, SessionCommand, SessionCommandHandler, SessionEngineIngress,
};

use crate::tui::state::{AppPhase, ToastKind};

use super::{SESSION_ENGINE_UNAVAILABLE_MESSAGE, TuiRuntime, child_navigation_anchor};

/// Applies session commands by enqueueing frontend-neutral engine intent.
pub(super) struct TuiSessionCommandAdapter<'a> {
    runtime: &'a mut TuiRuntime,
    ingress: &'a SessionEngineIngress,
    allow_submit_family: bool,
}

impl<'a> TuiSessionCommandAdapter<'a> {
    pub(super) fn new(
        runtime: &'a mut TuiRuntime,
        ingress: &'a SessionEngineIngress,
        allow_submit_family: bool,
    ) -> Self {
        Self {
            runtime,
            ingress,
            allow_submit_family,
        }
    }

    fn submit(&mut self, command: SessionCommand) -> Result<()> {
        let active_turn = self.runtime.engine_turn_is_active();
        let rejected = self.runtime.history_command_is_unavailable(&command)
            || active_turn
                && matches!(
                    command.active_turn_disposition(),
                    ActiveTurnCommandDisposition::Reject
                );
        if rejected {
            let message = self.runtime.state().t("runtime.turn_running");
            self.runtime.show_toast(message, ToastKind::Info);
            return Ok(());
        }
        let pending = match &command {
            SessionCommand::SubmitPrompt(prompt) => self
                .runtime
                .pending_submission
                .take_if(|entry| entry.id == prompt.id),
            _ => None,
        };
        if pending
            .as_ref()
            .is_some_and(|entry| entry.instance != self.runtime.displayed_instance)
        {
            self.runtime.show_toast(
                self.runtime.state().t("runtime.session_engine_unavailable"),
                ToastKind::Error,
            );
            return Ok(());
        }
        let handle = self.ingress.handle();
        if self.runtime.state().session_id.is_some()
            && self.runtime.displayed_instance != Some(handle.instance_id())
        {
            bail!(SESSION_ENGINE_UNAVAILABLE_MESSAGE);
        }
        if let SessionCommand::SubmitPrompt(prompt) = command {
            let queued = match handle.submit_prompt(prompt.clone()) {
                Ok(queued) => queued,
                Err(error) => {
                    if let Some(entry) = pending
                        && self.runtime.state.input_buffer.is_empty()
                        && self.runtime.state.composer_tokens.is_empty()
                        && !self.runtime.state.shell_mode
                        && !self.runtime.state.is_read_only_child_view()
                        && self
                            .ingress
                            .manager()
                            .get(handle.id())
                            .is_some_and(|live| live.instance_id() == handle.instance_id())
                    {
                        self.runtime.state.restore_composer(entry.composer);
                    }
                    return Err(error.into());
                }
            };
            if queued {
                self.runtime.preview_queued_prompt(prompt);
            } else {
                self.runtime.apply_session_transport_event(
                    crate::session::SessionTransportEvent::UserMessage(
                        crate::tui::UserMessageEvent::from_submission(prompt),
                    ),
                );
            }
            return Ok(());
        }
        let compact = command == SessionCommand::Compact;
        if handle.submit(command).is_err() {
            bail!(SESSION_ENGINE_UNAVAILABLE_MESSAGE);
        }
        if compact {
            self.runtime.state.mark_session_active();
            self.runtime.state.phase = AppPhase::Running;
            self.runtime.session_turn_active = true;
            let message = self.runtime.state.t("runtime.compacting_context");
            self.runtime.show_toast(message, ToastKind::Info);
        }
        Ok(())
    }
}

impl SessionCommandHandler for TuiSessionCommandAdapter<'_> {
    fn handle(&mut self, command: SessionCommand) -> Result<()> {
        match command {
            SessionCommand::SubmitPrompt(_) | SessionCommand::Compact
                if !self.allow_submit_family =>
            {
                // Mouse path must not start turns or compaction.
                Ok(())
            }
            SessionCommand::ViewChild {
                navigation,
                anchor_child_session_id: _,
            } => {
                let anchor_child_session_id = child_navigation_anchor(self.runtime.state());
                self.submit(SessionCommand::ViewChild {
                    navigation,
                    anchor_child_session_id,
                })
            }
            command => self.submit(command),
        }
    }
}
