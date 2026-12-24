use super::runner::{PermissionResponse, SessionTransportEvent, SessionTransportEventSender};
use super::{PermissionRequestEvent, SessionManager};
use crate::tool::{QuestionRequest, QuestionResponse, validate_question_answers};
use anyhow::{Result, anyhow};
use std::collections::btree_map::Entry;
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct InteractionId(u128);

impl InteractionId {
    fn next() -> Self {
        static PROCESS: LazyLock<u64> =
            LazyLock::new(|| getrandom::u64().expect("process identifier"));
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self((u128::from(*PROCESS) << 64) | u128::from(NEXT.fetch_add(1, Ordering::Relaxed)))
    }
}

impl fmt::Display for InteractionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl FromStr for InteractionId {
    type Err = std::num::ParseIntError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        u128::from_str_radix(value, 16).map(Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InteractionOutcome {
    Permission(PermissionResponse),
    Answered,
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InteractionError {
    Invalid(String),
    Closed,
}

impl fmt::Display for InteractionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(reason) => f.write_str(reason),
            Self::Closed => f.write_str("interaction is no longer pending"),
        }
    }
}

impl std::error::Error for InteractionError {}

#[derive(Debug, Clone, Default)]
pub(crate) struct Interactions {
    pub(crate) manager: SessionManager,
    closed: Arc<AtomicBool>,
    events: Option<mpsc::WeakUnboundedSender<SessionTransportEvent>>,
}

enum Reply {
    Permission(PermissionResponse),
    Answer(QuestionResponse),
    CancelQuestion(String),
    Cancel(String),
}

pub(super) struct Pending {
    owner: Arc<AtomicBool>,
    event: SessionTransportEvent,
    events: Option<SessionTransportEventSender>,
    deliver: Box<dyn FnOnce(Reply) -> bool + Send>,
}

impl Pending {
    fn validate(&self, reply: &Reply) -> Result<(), InteractionError> {
        use SessionTransportEvent::*;
        match (&self.event, reply) {
            (_, Reply::Cancel(_)) => Ok(()),
            (
                PermissionRequested { event, .. } | ChildPermissionRequested { event, .. },
                Reply::Permission(decision),
            ) => {
                if *decision == PermissionResponse::AllowAlways && !event.can_allow_always {
                    return Err(InteractionError::Invalid(
                        "session approval is unavailable for this request".into(),
                    ));
                }
                Ok(())
            }
            (
                QuestionRequested { request, .. } | ChildQuestionRequested { request, .. },
                Reply::Answer(answer),
            ) => validate_question_answers(&request.questions, &answer.answers)
                .map_err(|error| InteractionError::Invalid(error.to_string())),
            (
                QuestionRequested { .. } | ChildQuestionRequested { .. },
                Reply::CancelQuestion(_),
            ) => Ok(()),
            _ => Err(InteractionError::Invalid(
                "reply does not match the pending request".into(),
            )),
        }
    }

    fn finish(self, id: InteractionId, reply: Reply) -> Result<(), InteractionError> {
        let outcome = match &reply {
            Reply::Permission(decision) => InteractionOutcome::Permission(*decision),
            Reply::Answer(_) => InteractionOutcome::Answered,
            Reply::CancelQuestion(_) | Reply::Cancel(_) => InteractionOutcome::Cancelled,
        };
        let delivered = (self.deliver)(reply);
        if let Some(events) = self.events {
            let outcome = if delivered {
                outcome
            } else {
                InteractionOutcome::Cancelled
            };
            let _ = events.send(SessionTransportEvent::InteractionEnded { id, outcome });
        }
        if delivered {
            Ok(())
        } else {
            Err(InteractionError::Closed)
        }
    }
}

impl SessionManager {
    pub(crate) fn respond_permission(
        &self,
        id: InteractionId,
        response: PermissionResponse,
    ) -> Result<(), InteractionError> {
        self.respond(id, Reply::Permission(response))
    }

    pub(crate) fn answer_question(
        &self,
        id: InteractionId,
        response: QuestionResponse,
    ) -> Result<(), InteractionError> {
        self.respond(id, Reply::Answer(response))
    }

    pub(crate) fn cancel_question(
        &self,
        id: InteractionId,
        reason: impl Into<String>,
    ) -> Result<(), InteractionError> {
        self.respond(id, Reply::CancelQuestion(reason.into()))
    }

    pub(crate) fn cancel_interaction(
        &self,
        id: InteractionId,
        reason: impl Into<String>,
    ) -> Result<(), InteractionError> {
        self.respond(id, Reply::Cancel(reason.into()))
    }

    fn respond(&self, id: InteractionId, reply: Reply) -> Result<(), InteractionError> {
        let pending = {
            let mut pending = self
                .interactions
                .lock()
                .expect("interaction registry poisoned");
            let Entry::Occupied(entry) = pending.entry(id) else {
                return Err(InteractionError::Closed);
            };
            entry.get().validate(&reply)?;
            entry.remove()
        };
        pending.finish(id, reply)
    }
}

struct Wait<'a> {
    manager: &'a SessionManager,
    id: InteractionId,
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        let _ = self
            .manager
            .cancel_interaction(self.id, "interaction cancelled");
    }
}

impl Interactions {
    pub(crate) fn new(manager: SessionManager, events: SessionTransportEventSender) -> Self {
        Self {
            manager,
            events: Some(events.downgrade()),
            ..Self::default()
        }
    }

    pub(super) fn close(&self) {
        let removed = {
            let mut pending = self
                .manager
                .interactions
                .lock()
                .expect("interaction registry poisoned");
            self.closed.store(true, Ordering::Relaxed);
            pending
                .extract_if(.., |_, entry| Arc::ptr_eq(&entry.owner, &self.closed))
                .collect::<Vec<_>>()
        };
        for (id, item) in removed {
            let _ = item.finish(id, Reply::Cancel("session closed".into()));
        }
    }

    async fn wait(
        &self,
        runner_events: Option<SessionTransportEventSender>,
        build: impl FnOnce(InteractionId) -> SessionTransportEvent,
    ) -> Result<Reply> {
        let events = match &self.events {
            Some(events) => events.upgrade(),
            None => runner_events,
        }
        .ok_or_else(|| anyhow!("interactive session is unavailable"))?;
        let id = InteractionId::next();
        let event = build(id);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self
                .manager
                .interactions
                .lock()
                .expect("interaction registry poisoned");
            if self.closed.load(Ordering::Relaxed) {
                return Err(InteractionError::Closed.into());
            }
            pending.insert(
                id,
                Pending {
                    owner: Arc::clone(&self.closed),
                    event: event.clone(),
                    events: Some(events.clone()),
                    deliver: Box::new(move |reply| tx.send(reply).is_ok()),
                },
            );
            if events.send(event).is_err() {
                pending.remove(&id);
                return Err(anyhow!("interaction stream closed"));
            }
        }
        let _wait = Wait {
            manager: &self.manager,
            id,
        };
        match rx.await? {
            Reply::Cancel(reason) | Reply::CancelQuestion(reason) => Err(anyhow!(reason)),
            answer => Ok(answer),
        }
    }

    pub(super) async fn permission(
        &self,
        events: Option<SessionTransportEventSender>,
        event: PermissionRequestEvent,
        child_session_id: Option<String>,
        agent_name: Option<String>,
        parent_tool_call_id: Option<String>,
    ) -> Result<PermissionResponse> {
        let reply = self
            .wait(events, |id| match child_session_id {
                Some(child_session_id) => SessionTransportEvent::ChildPermissionRequested {
                    child_session_id,
                    agent_name,
                    parent_tool_call_id,
                    event,
                    id,
                },
                None => SessionTransportEvent::PermissionRequested { event, id },
            })
            .await?;
        let Reply::Permission(response) = reply else {
            unreachable!()
        };
        Ok(response)
    }

    pub(super) async fn question(
        &self,
        events: Option<SessionTransportEventSender>,
        request: QuestionRequest,
        child_session_id: Option<String>,
    ) -> Result<QuestionResponse> {
        let reply = self
            .wait(events, |id| match child_session_id {
                Some(child_session_id) => SessionTransportEvent::ChildQuestionRequested {
                    child_session_id,
                    request,
                    id,
                },
                None => SessionTransportEvent::QuestionRequested { request, id },
            })
            .await?;
        let Reply::Answer(response) = reply else {
            unreachable!()
        };
        Ok(response)
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/interaction/interaction_tests.rs"]
mod tests;
