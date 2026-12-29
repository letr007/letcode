use super::{
    Event, ServerBridge, project_history_messages, restore_transcript_records_for_session,
};
use crate::server::web::bridge::{child_active_turn, restore_child_text};
use crate::session::{ChildSubscription, SessionTransportEvent};
use serde_json::{Value, json};

pub(super) struct ChildStream {
    parent: String,
    instance: String,
    id: String,
    current: Option<ChildSubscription>,
}

impl ChildStream {
    pub(super) fn new(bridge: &ServerBridge, instance: &str, id: &str) -> Self {
        Self {
            parent: bridge.current_session_id(),
            instance: instance.to_owned(),
            id: id.to_owned(),
            current: None,
        }
    }

    pub(super) fn bind(&mut self, bridge: &ServerBridge) -> Option<Event> {
        let Some(mut child) = bridge.subscribe_child(&self.id) else {
            return Some(self.finish());
        };
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.instance_id == child.instance_id)
        {
            return None;
        }
        let mut records = std::mem::take(&mut child.records);
        restore_transcript_records_for_session(&mut records, &self.id);
        restore_transcript_records_for_session(&mut records, &self.parent);
        let output = json!({
            "kind":"snapshot",
            "messages": project_history_messages(&records),
            "active_turn": child_active_turn(&child),
        });
        self.current = Some(child);
        Some(self.frame(output))
    }

    fn finish(&mut self) -> Event {
        let end = self.frame(json!({"kind":"closed"}));
        self.current = None;
        end
    }

    pub(super) fn started(&self, payload: &Value) -> bool {
        payload["started"] == true && payload["child_session_id"] == self.id
    }

    fn frame(&self, output: Value) -> Event {
        Event::default().event("child_session_output").json_data(json!({
            "session_id": self.parent,
            "instance_id": self.instance,
            "child_session_id": self.id,
            "child_instance_id": self.current.as_ref().map(|child| child.instance_id.to_string()),
            "output":output,
        })).expect("serializable child update")
    }

    pub(super) async fn next(stream: &mut Option<Self>) -> Event {
        let Some(active) = stream.as_mut() else {
            return std::future::pending().await;
        };
        let Some(child) = active.current.as_mut() else {
            return std::future::pending().await;
        };
        while let Some(event) = child.events.recv().await {
            use SessionTransportEvent::*;
            child.view.apply(&event);
            let change = match event {
                AssistantDelta(delta) => {
                    json!({"kind":"assistant_delta","message_id":delta.message_id,"delta":delta.delta})
                }
                ReasoningDelta(delta) => {
                    json!({"kind":"reasoning_delta","item_id":delta.item_id,"delta":delta.delta})
                }
                ToolOutputDelta(delta) => {
                    json!({"kind":"tool_output_delta","call_id":delta.call_id,
                    "chunk": restore_child_text(&active.parent, &active.id, &delta.chunk)})
                }
                TurnFinished { .. } => break,
                ToolPending(_)
                | ToolStarted(_)
                | PermissionRequested { .. }
                | QuestionRequested { .. }
                | InteractionEnded { .. } => {
                    json!({"kind":"snapshot","active_turn":child_active_turn(child)})
                }
                TurnStarted
                | UserMessage(_)
                | AssistantPersisted { .. }
                | AssistantDone { .. }
                | ReasoningDone(_)
                | ToolFinished(_)
                | ToolCancelled(_)
                | ToolBatchFinished => {
                    json!({"kind":"snapshot","active_turn":child_active_turn(child),"refresh":true})
                }
                _ => continue,
            };
            return active.frame(change);
        }
        active.finish()
    }
}
