use super::handle::{SessionClosed, SessionHandle};
use super::interaction::Interactions;
use super::output::ReplyPart;
use super::subscription::{Publication, SessionTransportEventSender};
use super::{
    ErrorEvent, SessionEvent, SessionInstanceId, SessionManager, SessionTransportEvent,
    SessionView, ToolFinishedEvent, ToolOutputDeltaEvent, ToolStartedEvent, TranscriptRecorder,
    TurnOutcome,
};
use crate::agent::Agent;
use crate::event_store::TranscriptRecord;
use crate::session::subagent::SubagentStatus;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock, Weak};
use tokio::sync::{Notify, mpsc};

pub(crate) struct ChildSubscription {
    pub instance_id: SessionInstanceId,
    pub parent_session_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub records: Vec<TranscriptRecord>,
    pub view: SessionView,
    pub events: mpsc::UnboundedReceiver<SessionTransportEvent>,
}

impl ChildSubscription {
    pub(crate) fn live_events(&self) -> Vec<SessionEvent> {
        let mut events = self
            .view
            .output
            .reply
            .iter()
            .map(|part| match part {
                ReplyPart::Assistant(delta) => SessionEvent::AssistantDelta(delta.clone()),
                ReplyPart::Reasoning(delta) => SessionEvent::ReasoningDelta(delta.clone()),
            })
            .collect::<Vec<_>>();
        for (id, event) in &self.view.tools {
            events.extend(event.session_event());
            if let Some(window) = self.view.output.tools.get(id) {
                events.extend(window.chunks().map(|(stream, chunk)| {
                    SessionEvent::ToolOutputDelta(ToolOutputDeltaEvent::new(id, stream, chunk))
                }));
            }
        }
        events
    }
}

pub(super) struct ChildRelay {
    root: Publication,
    parent: Option<Publication>,
    child_session_id: String,
    agent_name: String,
    parent_tool_call_id: Option<String>,
}

impl ChildRelay {
    fn report(&self, mut event: SessionTransportEvent) {
        if let Some(parent) = &self.parent {
            parent.child_progress(event.clone());
            if let SessionTransportEvent::ChildSessionEvent {
                parent_tool_call_id,
                ..
            }
            | SessionTransportEvent::ChildPermissionRequested {
                parent_tool_call_id,
                ..
            } = &mut event
            {
                *parent_tool_call_id = None;
            }
        }
        self.root.child_progress(event);
    }

    pub(super) fn forward(&self, event: SessionTransportEvent) -> SessionTransportEvent {
        use SessionTransportEvent::*;
        let progress = match &event {
            ChildPermissionRequested {
                event: request, id, ..
            } => {
                self.report(event.clone());
                return PermissionRequested {
                    event: request.clone(),
                    id: *id,
                };
            }
            ChildQuestionRequested { request, id, .. } => {
                self.report(event.clone());
                return QuestionRequested {
                    request: request.clone(),
                    id: *id,
                };
            }
            InteractionEnded { .. } => {
                self.report(event.clone());
                return event;
            }
            ToolStarted(tool) => Some(SessionEvent::ToolStarted(ToolStartedEvent {
                call_id: tool.call_id.clone(),
                name: tool.name.clone(),
                summary: tool.summary.clone(),
                arguments: None,
            })),
            ToolFinished(tool) => Some(SessionEvent::ToolFinished(ToolFinishedEvent {
                call_id: tool.call_id.clone(),
                name: tool.name.clone(),
                summary: tool.summary.clone(),
                outcome: tool.outcome,
                duration_ms: tool.duration_ms,
                output: None,
            })),
            TurnStarted
            | TurnFinished { .. }
            | ToolPending(_)
            | ToolCancelled(_)
            | PermissionResolved(_)
            | TokenUsage(_)
            | PreparedTokenUsage(_)
            | SessionTokenUsage(_)
            | Error(_)
            | Notice(_)
            | ProcessIssue(_)
            | RetryScheduled(_)
            | RetryStarted(_) => event.session_event(),
            _ => None,
        };
        if let Some(progress) = progress {
            self.report(ChildSessionEvent {
                child_session_id: self.child_session_id.clone(),
                agent_name: Some(self.agent_name.clone()),
                parent_tool_call_id: self.parent_tool_call_id.clone(),
                event: progress,
            });
        }
        event
    }
}

#[derive(Clone, Default)]
pub(super) struct ChildRegistry(Arc<Mutex<HashMap<String, Arc<Child>>>>);

struct Child {
    instance_id: SessionInstanceId,
    parent_session_id: String,
    run_id: String,
    agent_name: String,
    transcript: Option<Weak<Mutex<TranscriptRecorder>>>,
    publication: Publication,
    interactions: Interactions,
    stopped: Notify,
}

impl Child {
    fn close(&self, outcome: TurnOutcome, error: Option<&str>) {
        self.interactions.close();
        if let Some(error) = error {
            let _ = self
                .publication
                .publish(SessionTransportEvent::Error(ErrorEvent::new(error)), |_| {});
        }
        let _ = self
            .publication
            .publish(SessionTransportEvent::TurnFinished { outcome }, |_| {});
        self.stopped.notify_one();
    }
}

impl ChildRegistry {
    pub(super) fn close(&self) {
        let mut active = self.0.lock().expect("child registry poisoned");
        for (_, child) in active.drain() {
            child.close(TurnOutcome::Interrupted, None);
        }
    }

    fn finish(&self, id: &str, run_id: &str, outcome: TurnOutcome, failure: Option<&str>) {
        let mut active = self.0.lock().expect("child registry poisoned");
        if let Some(child) = active.get(id)
            && child.run_id == run_id
        {
            child.close(outcome, failure);
            active.remove(id);
        }
    }
}

impl SessionHandle {
    pub(crate) fn subscribe_child(&self, id: &str) -> Option<ChildSubscription> {
        let children = &self.0.children.0;
        let child = children
            .lock()
            .expect("child registry poisoned")
            .get(id)?
            .clone();
        let transcript = match &child.transcript {
            Some(recorder) => Some(recorder.upgrade()?),
            None => None,
        };
        let recorder = transcript
            .as_ref()
            .map(|recorder| recorder.lock().expect("child transcript poisoned"));
        let active = children.lock().expect("child registry poisoned");
        if active.get(id)?.instance_id != child.instance_id {
            return None;
        }
        let subscription = child.publication.subscribe(false);
        drop(active);
        Some(ChildSubscription {
            instance_id: child.instance_id,
            parent_session_id: child.parent_session_id.clone(),
            child_session_id: id.to_owned(),
            agent_name: child.agent_name.clone(),
            records: recorder.map_or_else(Vec::new, |recorder| recorder.records().to_vec()),
            view: subscription.view,
            events: subscription.events,
        })
    }
}

#[derive(Clone)]
pub(crate) struct ChildOwner(pub(super) Weak<RwLock<SessionHandle>>);

impl ChildOwner {
    pub(crate) fn activate(
        &self,
        run_id: &str,
        parent_session_id: &str,
        child_session_id: &str,
        agent_name: &str,
        agent: &Agent,
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        parent_tool_call_id: Option<String>,
    ) -> anyhow::Result<ChildLease> {
        let root = self
            .0
            .upgrade()
            .ok_or(SessionClosed)?
            .read()
            .expect("session selection poisoned")
            .clone();
        let mut view = SessionView::installed(
            agent,
            child_session_id.into(),
            None,
            agent.runtime_context()?,
            agent.route_display_name(),
            agent.resolved_model_route().is_some_and(|route| {
                route
                    .auth
                    .credential
                    .as_deref()
                    .is_some_and(|key| !key.trim().is_empty())
            }),
        );
        let mut recorder = transcript.lock().expect("child transcript poisoned");
        view.restore_history(recorder.records());
        let lease = root.0.manager.register_child(
            &root,
            run_id,
            parent_session_id,
            agent_name,
            parent_tool_call_id,
            view,
            Some(Arc::downgrade(transcript)),
        )?;
        let registry = Arc::downgrade(&lease.registry.0);
        let run_id = lease.child.run_id.clone();
        let child_id = lease.id.clone();
        recorder.on_io_failure(move |error| {
            if let Some(registry) = registry.upgrade() {
                ChildRegistry(registry).finish(
                    &child_id,
                    &run_id,
                    TurnOutcome::Failed,
                    Some(error),
                );
            }
        });
        Ok(lease)
    }
}

impl SessionManager {
    fn register_child(
        &self,
        root: &SessionHandle,
        run_id: &str,
        parent_session_id: &str,
        agent_name: &str,
        parent_tool_call_id: Option<String>,
        view: SessionView,
        transcript: Option<Weak<Mutex<TranscriptRecorder>>>,
    ) -> Result<ChildLease, SessionClosed> {
        self.with_active(root, |endpoint| {
            let id = view.projection.session_id.clone();
            let mut active = endpoint.children.0.lock().expect("child registry poisoned");
            let parent = active
                .get(parent_session_id)
                .map(|parent| parent.publication.clone());
            let publication = Publication::child(
                view,
                ChildRelay {
                    root: endpoint.publication.clone(),
                    parent: parent.clone(),
                    child_session_id: id.clone(),
                    agent_name: agent_name.into(),
                    parent_tool_call_id,
                },
            );
            let events = SessionTransportEventSender::Live(publication.clone());
            let child = Arc::new(Child {
                instance_id: SessionInstanceId::new(),
                parent_session_id: parent_session_id.into(),
                run_id: run_id.into(),
                agent_name: agent_name.into(),
                transcript,
                publication,
                interactions: Interactions::new(self.clone(), events.clone()),
                stopped: Notify::new(),
            });
            active.insert(id.clone(), Arc::clone(&child));
            let _ = events.send(SessionTransportEvent::TurnStarted);
            ChildLease {
                parent,
                registry: endpoint.children.clone(),
                id,
                child,
            }
        })
    }
}

pub(crate) struct ChildLease {
    parent: Option<Publication>,
    registry: ChildRegistry,
    id: String,
    child: Arc<Child>,
}

impl ChildLease {
    pub(crate) fn events(&self) -> SessionTransportEventSender {
        SessionTransportEventSender::Live(self.child.publication.clone())
    }

    pub(crate) fn parent_events(&self) -> Option<SessionTransportEventSender> {
        self.parent.clone().map(SessionTransportEventSender::Live)
    }

    pub(crate) fn interactions(&self) -> Interactions {
        self.child.interactions.clone()
    }

    pub(crate) async fn stopped(&self) {
        self.child.stopped.notified().await;
    }

    pub(crate) fn finish(&self, status: SubagentStatus) {
        let outcome = match status {
            SubagentStatus::Completed => TurnOutcome::Completed,
            SubagentStatus::Cancelled => TurnOutcome::Interrupted,
            SubagentStatus::Running => unreachable!(),
            SubagentStatus::Failed | SubagentStatus::TimedOut | SubagentStatus::BudgetExhausted => {
                TurnOutcome::Failed
            }
        };
        self.registry
            .finish(&self.id, &self.child.run_id, outcome, None);
    }
}

impl Drop for ChildLease {
    fn drop(&mut self) {
        self.finish(SubagentStatus::Cancelled);
    }
}

#[cfg(test)]
pub(crate) fn register_test_child(parent: &SessionHandle, id: &str, run_id: &str) -> ChildLease {
    let view = SessionView::new(super::SessionEngineProjection {
        session_id: id.into(),
        ..Default::default()
    });
    parent
        .0
        .manager
        .register_child(parent, run_id, parent.id(), "explorer", None, view, None)
        .unwrap()
}

#[cfg(test)]
#[path = "../../tests/internal/session/child/child_tests.rs"]
mod tests;
