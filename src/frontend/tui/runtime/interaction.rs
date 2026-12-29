use std::collections::VecDeque;

use crate::frontend::tui::{AppPhase, PermissionView};
use crate::session::{InteractionError, InteractionId, PermissionResponse, SessionManager};

use super::{PendingQuestionState, ToastKind, TuiRuntime};

pub(super) enum Prompt {
    Permission(PermissionView),
    Question(PendingQuestionState),
}

struct Request {
    id: InteractionId,
    child: Option<String>,
}

#[derive(Default)]
pub(super) struct Interactions {
    current: Option<Request>,
    waiting: VecDeque<(Request, Prompt)>,
    parent_phase: AppPhase,
}

impl TuiRuntime {
    pub(super) fn enqueue_interaction(
        &mut self,
        id: InteractionId,
        child: Option<&str>,
        prompt: Prompt,
    ) {
        self.state.set_interaction_waiting(child, true);
        self.interactions.waiting.push_back((
            Request {
                id,
                child: child.map(str::to_owned),
            },
            prompt,
        ));
        if self.interactions.current.is_none() {
            self.show_next_interaction();
        }
    }

    fn show_next_interaction(&mut self) {
        let Some((request, prompt)) = self.interactions.waiting.pop_front() else {
            return;
        };
        self.interactions.current = Some(request);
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
        let request = if let Some(request) = self
            .interactions
            .current
            .take_if(|request| request.id == id)
        {
            self.state.pending_question = None;
            self.state.pending_permission = None;
            self.state.phase = self.interactions.parent_phase;
            self.show_next_interaction();
            request
        } else if let Some((request, _)) = self
            .interactions
            .waiting
            .iter()
            .position(|(queued, _)| queued.id == id)
            .and_then(|index| self.interactions.waiting.remove(index))
        {
            request
        } else {
            return;
        };
        let waiting = self
            .interactions
            .current
            .iter()
            .chain(self.interactions.waiting.iter().map(|(queued, _)| queued))
            .any(|other| other.child == request.child);
        self.state
            .set_interaction_waiting(request.child.as_deref(), waiting);
    }

    pub(super) fn clear_interactions(&mut self) {
        for (request, _) in self.interactions.waiting.drain(..) {
            self.state
                .set_interaction_waiting(request.child.as_deref(), false);
        }
        if let Some(request) = &self.interactions.current {
            self.end_interaction(request.id);
        }
    }

    pub(super) fn respond_permission(&mut self, response: PermissionResponse) {
        self.respond_to_interaction(|manager, id| manager.respond_permission(id, response));
    }

    pub(super) fn respond_to_interaction(
        &mut self,
        reply: impl FnOnce(&SessionManager, InteractionId) -> Result<(), InteractionError>,
    ) {
        let Some(id) = self.interactions.current.as_ref().map(|request| request.id) else {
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
