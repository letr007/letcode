use super::runner::{PermissionResponse, SessionTransportEvent, SessionTransportEventSender};
use super::{PermissionRequestEvent, SessionManager};
use crate::tool::{QuestionRequest, QuestionResponse, validate_question_answers};
use anyhow::{Result, anyhow};
use std::collections::{BTreeMap, btree_map::Entry};
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct InteractionId(u128);

impl InteractionId {
    fn next() -> Self {
        Self(super::manager::next_id())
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

#[derive(Default)]
pub(super) struct UserWait(Arc<Mutex<WaitIntervals>>);

#[derive(Default)]
struct WaitIntervals {
    count: usize,
    since: Option<Instant>,
    total: Duration,
}

pub(super) struct Waiting(Arc<Mutex<WaitIntervals>>);

impl UserWait {
    pub(super) fn start(&self) -> Waiting {
        let mut state = self.0.lock().expect("user wait clock poisoned");
        state.count += 1;
        state.since.get_or_insert_with(Instant::now);
        Waiting(Arc::clone(&self.0))
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        let state = self.0.lock().expect("user wait clock poisoned");
        let active = state.since.map(|start| start.elapsed()).unwrap_or_default();
        (state.total + active).as_millis() as u64
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut state = self.0.lock().expect("user wait clock poisoned");
        state.count -= 1;
        if state.count == 0
            && let Some(start) = state.since.take()
        {
            state.total += start.elapsed();
        }
    }
}

pub(super) type PendingInteractions = Arc<Mutex<BTreeMap<InteractionId, Pending>>>;

#[derive(Clone, Default)]
pub(crate) struct Interactions {
    pending: PendingInteractions,
    closed: Arc<AtomicBool>,
    events: Option<super::subscription::WeakEventSender>,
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
        respond(&self.interactions, id, Reply::Permission(response))
    }

    pub(crate) fn answer_question(
        &self,
        id: InteractionId,
        response: QuestionResponse,
    ) -> Result<(), InteractionError> {
        respond(&self.interactions, id, Reply::Answer(response))
    }

    pub(crate) fn cancel_question(
        &self,
        id: InteractionId,
        reason: impl Into<String>,
    ) -> Result<(), InteractionError> {
        respond(&self.interactions, id, Reply::CancelQuestion(reason.into()))
    }

    pub(crate) fn cancel_interaction(
        &self,
        id: InteractionId,
        reason: impl Into<String>,
    ) -> Result<(), InteractionError> {
        respond(&self.interactions, id, Reply::Cancel(reason.into()))
    }
}

fn respond(
    pending: &PendingInteractions,
    id: InteractionId,
    reply: Reply,
) -> Result<(), InteractionError> {
    let mut pending = pending.lock().expect("interaction registry poisoned");
    let Entry::Occupied(entry) = pending.entry(id) else {
        return Err(InteractionError::Closed);
    };
    entry.get().validate(&reply)?;
    entry.remove().finish(id, reply)
}

struct Wait<'a> {
    pending: &'a PendingInteractions,
    id: InteractionId,
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        let _ = respond(
            self.pending,
            self.id,
            Reply::Cancel("interaction cancelled".into()),
        );
    }
}

impl Interactions {
    pub(crate) fn new(
        manager: SessionManager,
        events: impl Into<SessionTransportEventSender>,
    ) -> Self {
        Self {
            pending: manager.interactions,
            events: Some(events.into().downgrade()),
            ..Self::default()
        }
    }

    pub(super) fn reopen(&self) -> Self {
        Self {
            pending: self.pending.clone(),
            events: self.events.clone(),
            closed: Arc::default(),
        }
    }

    pub(super) fn close(&self) {
        let removed = {
            let mut pending = self.pending.lock().expect("interaction registry poisoned");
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
            let mut pending = self.pending.lock().expect("interaction registry poisoned");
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
            pending: &self.pending,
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
