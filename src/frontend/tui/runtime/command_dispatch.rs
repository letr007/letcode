use super::{SESSION_ENGINE_UNAVAILABLE_MESSAGE, TuiRuntime, child_navigation_anchor};
use crate::frontend::tui::state::{AppPhase, ToastKind};
use crate::session::{
    ActiveTurnCommandDisposition, ErrorEvent, SessionCommand, SessionEngineIngress,
    SessionTransportEvent,
};
use anyhow::{Result, bail};

pub(super) fn dispatch_command(
    runtime: &mut TuiRuntime,
    mut command: SessionCommand,
    ingress: &SessionEngineIngress,
    allow_submit_family: bool,
) {
    if !allow_submit_family
        && matches!(
            command,
            SessionCommand::SubmitPrompt(_) | SessionCommand::Compact
        )
    {
        return;
    }
    if let SessionCommand::ViewChild {
        anchor_child_session_id,
        ..
    } = &mut command
    {
        *anchor_child_session_id = child_navigation_anchor(runtime.state());
    }
    if submit(runtime, command, ingress).is_err() {
        handle_session_engine_unavailable(runtime);
    }
}

fn submit(
    runtime: &mut TuiRuntime,
    command: SessionCommand,
    ingress: &SessionEngineIngress,
) -> Result<()> {
    let active_turn = runtime.engine_turn_is_active();
    let rejected = runtime.history_command_is_unavailable(&command)
        || active_turn
            && matches!(
                command.active_turn_disposition(),
                ActiveTurnCommandDisposition::Reject
            );
    if rejected {
        let message = runtime.state().t("runtime.turn_running");
        runtime.show_toast(message, ToastKind::Info);
        return Ok(());
    }
    let pending = match &command {
        SessionCommand::SubmitPrompt(prompt) => runtime
            .pending_submission
            .take_if(|entry| entry.id == prompt.id),
        _ => None,
    };
    if pending
        .as_ref()
        .is_some_and(|entry| entry.instance != runtime.displayed_instance)
    {
        runtime.show_toast(
            runtime.state().t("runtime.session_engine_unavailable"),
            ToastKind::Error,
        );
        return Ok(());
    }
    let handle = ingress.handle();
    if runtime.state().session_id.is_some()
        && runtime.displayed_instance != Some(handle.instance_id())
    {
        bail!(SESSION_ENGINE_UNAVAILABLE_MESSAGE);
    }
    if let SessionCommand::SubmitPrompt(prompt) = command {
        let queued = match handle.submit_prompt(prompt.clone()) {
            Ok(queued) => queued,
            Err(error) => {
                if let Some(entry) = pending
                    && runtime.state.input_buffer.is_empty()
                    && runtime.state.composer_tokens.is_empty()
                    && !runtime.state.shell_mode
                    && !runtime.state.is_read_only_child_view()
                    && ingress
                        .manager()
                        .get(handle.id())
                        .is_some_and(|live| live.instance_id() == handle.instance_id())
                {
                    runtime.state.restore_composer(entry.composer);
                }
                return Err(error.into());
            }
        };
        if queued {
            runtime.preview_queued_prompt(prompt);
        } else {
            runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
                crate::session::UserMessageEvent::from_submission(prompt),
            ));
        }
        return Ok(());
    }
    let compact = command == SessionCommand::Compact;
    if handle.submit(command).is_err() {
        bail!(SESSION_ENGINE_UNAVAILABLE_MESSAGE);
    }
    if compact {
        runtime.state.mark_session_active();
        runtime.state.phase = AppPhase::Running;
        runtime.session_turn_active = true;
        let message = runtime.state.t("runtime.compacting_context");
        runtime.show_toast(message, ToastKind::Info);
    }
    Ok(())
}

fn handle_session_engine_unavailable(runtime: &mut TuiRuntime) {
    runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
        runtime.state.t("runtime.session_engine_unavailable"),
    )));
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: crate::session::TurnOutcome::Aborted,
    });
    runtime.clear_unaccepted_queued_prompt();
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/runtime/command_dispatch/command_dispatch_integration_tests.rs"]
mod integration_tests;
