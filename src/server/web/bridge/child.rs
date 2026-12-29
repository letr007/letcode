use super::{
    ActiveToolView, ActiveTurnView, OutputWindow, SessionEvent, current_step_for_tool_mut,
    find_active_tool_mut, push_assistant_delta, push_reasoning_delta,
};
use crate::session::ChildSubscription;

pub(in crate::server::web) fn restore_child_text(
    parent_id: &str,
    child_id: &str,
    text: &str,
) -> String {
    let child = crate::session::redact::restore_session_text(child_id, text);
    crate::session::redact::restore_session_text(parent_id, &child)
}

pub(in crate::server::web) fn child_active_turn(child: &ChildSubscription) -> ActiveTurnView {
    let mut active = ActiveTurnView {
        timing: child.view.turn_timing,
        ..Default::default()
    };
    let restore =
        |text: &str| restore_child_text(&child.parent_session_id, &child.child_session_id, text);
    for event in child.live_events() {
        match event {
            SessionEvent::AssistantDelta(ev) => {
                push_assistant_delta(&mut active, ev.message_id.as_deref(), &ev.delta, None);
            }
            SessionEvent::ReasoningDelta(ev) => {
                let id = (!ev.item_id.is_empty()).then_some(ev.item_id.as_str());
                push_reasoning_delta(&mut active, id, &ev.delta, None);
            }
            SessionEvent::ToolPending(ev) => {
                current_step_for_tool_mut(&mut active, None)
                    .tools
                    .push(ActiveToolView {
                        started_at_ms: None,
                        finished_at_ms: None,
                        duration_ms: None,
                        call_id: ev.call_id,
                        name: ev.name.clone(),
                        summary: ev.name,
                        arguments: None,
                        status: "pending".into(),
                        output: OutputWindow::default(),
                    });
            }
            SessionEvent::ToolStarted(ev) => {
                current_step_for_tool_mut(&mut active, None)
                    .tools
                    .push(ActiveToolView {
                        started_at_ms: child.view.tool_started_at_ms.get(&ev.call_id).copied(),
                        finished_at_ms: None,
                        duration_ms: None,
                        call_id: ev.call_id,
                        name: ev.name,
                        summary: restore(&ev.summary),
                        arguments: ev.arguments.as_deref().map(restore),
                        status: "running".into(),
                        output: OutputWindow::default(),
                    });
            }
            SessionEvent::ToolOutputDelta(ev) => {
                if let Some(tool) = find_active_tool_mut(&mut active, &ev.call_id) {
                    tool.output.push(ev.stream, &restore(&ev.chunk));
                }
            }
            _ => {}
        }
    }
    active
}
