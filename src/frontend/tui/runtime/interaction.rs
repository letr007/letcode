use std::collections::VecDeque;

use crate::frontend::tui::{AppPhase, PermissionView};
use crate::session::{InteractionError, InteractionId, PermissionResponse, SessionManager};

use super::{PendingQuestionState, ToastKind, TuiRuntime};

pub(super) enum Prompt {
    Permission(PermissionView),
    Question(PendingQuestionState),
}

#[derive(Default)]
pub(super) struct Interactions {
    current: Option<InteractionId>,
    waiting: VecDeque<(InteractionId, Prompt)>,
    parent_phase: AppPhase,
}

impl TuiRuntime {
    pub(super) fn enqueue_interaction(&mut self, id: InteractionId, prompt: Prompt) {
        self.interactions.waiting.push_back((id, prompt));
        if self.interactions.current.is_none() {
            self.show_next_interaction();
        }
    }

    fn show_next_interaction(&mut self) {
        let Some((id, prompt)) = self.interactions.waiting.pop_front() else {
            return;
        };
        self.interactions.current = Some(id);
        self.interactions.parent_phase = self.state.phase;
        self.state.toast = None;
        match prompt {
            Prompt::Permission(permission) => {
                self.state
                    .set_pending_permission_projection(Some(permission));
            }
            Prompt::Question(question) => self.state.pending_question = Some(question),
        }
        self.state.phase = AppPhase::WaitingForPermission;
    }

    pub(super) fn update_interaction_phase(&mut self) {
        if self.interactions.current.is_some() && self.state.phase != AppPhase::WaitingForPermission
        {
            self.interactions.parent_phase = self.state.phase;
            self.state.phase = AppPhase::WaitingForPermission;
        }
    }

    pub(super) fn end_interaction(&mut self, id: InteractionId) {
        if self.interactions.current != Some(id) {
            self.interactions
                .waiting
                .retain(|(queued, _)| *queued != id);
            return;
        }
        self.interactions.current = None;
        self.state.pending_question = None;
        self.state.pending_permission = None;
        self.state.phase = self.interactions.parent_phase;
        self.show_next_interaction();
    }

    pub(super) fn clear_interactions(&mut self) {
        self.interactions.waiting.clear();
        if let Some(id) = self.interactions.current {
            self.end_interaction(id);
        }
    }

    pub(super) fn respond_permission(&mut self, response: PermissionResponse) {
        self.respond_to_interaction(|manager, id| manager.respond_permission(id, response));
    }

    pub(super) fn respond_to_interaction(
        &mut self,
        reply: impl FnOnce(&SessionManager, InteractionId) -> Result<(), InteractionError>,
    ) {
        let Some(id) = self.interactions.current else {
            return;
        };
        match reply(&self.manager, id) {
            Ok(()) | Err(InteractionError::Closed) => self.end_interaction(id),
            Err(InteractionError::Invalid(message)) => {
                self.state.show_toast(message, ToastKind::Error)
            }
        }
    }
}
