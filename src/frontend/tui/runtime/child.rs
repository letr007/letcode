use super::{SessionEvent, SessionEventBudget, TuiRuntime};
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::session::restore::default_resume_cursor;
use anyhow::Result;
use tokio::sync::mpsc::error::TryRecvError;

pub(super) fn is_detail(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::TurnStarted
            | SessionEvent::UserMessage(_)
            | SessionEvent::AssistantDelta(_)
            | SessionEvent::AssistantPersisted { .. }
            | SessionEvent::AssistantDone { .. }
            | SessionEvent::ReasoningDelta(_)
            | SessionEvent::ReasoningDone(_)
            | SessionEvent::ToolPending(_)
            | SessionEvent::ToolStarted(_)
            | SessionEvent::ToolOutputDelta(_)
            | SessionEvent::ToolFinished(_)
            | SessionEvent::ToolCancelled(_)
            | SessionEvent::ToolBatchFinished
            | SessionEvent::TurnFinished { .. }
    )
}

impl TuiRuntime {
    pub(super) fn bind_child(
        &mut self,
        parent: &str,
        id: &str,
        index: usize,
        total: usize,
        ordinal: u32,
    ) -> Result<bool> {
        let Some(mut child) = self
            .manager
            .get(parent)
            .and_then(|handle| handle.subscribe_child(id))
        else {
            return Ok(false);
        };
        if self
            .child_subscription
            .as_ref()
            .is_some_and(|previous| previous.instance_id == child.instance_id)
            && self.state.child_view_metadata().is_some_and(|view| {
                view.record_count == child.records.len()
                    && view.index == index
                    && view.total == total
            })
        {
            return Ok(true);
        }
        let snapshot = crate::projection::project_runtime_restore_snapshot(
            id.to_owned(),
            std::mem::take(&mut child.records),
            default_resume_cursor(),
            &[],
        )?;
        let context = RuntimeActiveContext::try_from(&snapshot.snapshot)?;
        self.state
            .try_replace_child_timeline_from_records_with_runtime_context(
                &snapshot.records,
                parent,
                id,
                child.agent_name.clone(),
                index,
                total,
                ordinal,
                context,
                None,
            )?;
        if child.view.running {
            self.state.apply_child_session_event_with_agent(
                id,
                Some(&child.agent_name),
                None,
                SessionEvent::TurnStarted,
            );
        }
        for event in child.live_events() {
            self.state.apply_child_session_event_with_agent(
                id,
                Some(&child.agent_name),
                None,
                event,
            );
        }
        self.state
            .active_timeline_mut()
            .restore_live_timing(child.view.turn_timing, &child.view.tool_started_at_ms);
        self.child_subscription = Some(child);
        Ok(true)
    }

    pub(super) fn drain_child_events(&mut self, budget: &mut SessionEventBudget) {
        while budget.can_process() {
            let Some(child) = self.child_subscription.as_mut() else {
                break;
            };
            let event = match child.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.child_subscription = None;
                    break;
                }
            };
            budget.consume();
            let Some(event) = event.into_session_event().filter(is_detail) else {
                continue;
            };
            let finished = matches!(event, SessionEvent::TurnFinished { .. });
            self.state.apply_child_session_event_with_agent(
                &child.child_session_id,
                Some(&child.agent_name),
                None,
                event,
            );
            if finished {
                self.child_subscription = None;
                break;
            }
        }
    }
}
