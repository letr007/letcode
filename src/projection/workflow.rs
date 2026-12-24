use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::workflow_state::{AutoContinueState, WorkflowState};

pub(crate) struct WorkflowProjection {
    pub state: WorkflowState,
    pub has_todos: bool,
    pub has_auto_continue: bool,
}

pub(crate) fn project_workflow_state(records: &[TranscriptRecord]) -> WorkflowProjection {
    let mut projection = WorkflowProjection {
        state: WorkflowState::default(),
        has_todos: false,
        has_auto_continue: false,
    };
    for record in records {
        match &record.event {
            TranscriptEvent::UserMessage { .. }
            | TranscriptEvent::TurnStarted(_)
            | TranscriptEvent::TurnInterrupted { .. }
            | TranscriptEvent::Error { .. } => {
                projection.state.auto_continue = AutoContinueState::default();
                projection.has_auto_continue = false;
            }
            TranscriptEvent::TodoSnapshot { items } => {
                projection.state.todos = items.clone();
                projection.has_todos = !items.is_empty();
            }
            TranscriptEvent::AutoContinueChanged { state } => {
                projection.state.auto_continue = state.clone();
                projection.has_auto_continue = true;
            }
            _ => {}
        }
    }
    projection
}
