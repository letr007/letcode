use crate::agent::iteration::{AgentIterationDriver, AgentIterationOutcome, run_iteration};
use crate::agent::{Agent, AgentEvent, AgentTurnContext, AgentTurnDriver, SubagentDelegate};
use crate::configuration::SubmitWhileRunning;
use crate::event_store::{SubagentRunSummary, TurnStartedEvent};
use crate::model::runtime::ModelTurnContext;
use crate::model::{FailureKind, FailurePhase, ModelFailure, ResolvedModelRoute};
use crate::projection::user_content::UserMessageContent;
use crate::session::permission::{PermissionApproval, PermissionRequest};

use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Boundary {
    FirstRequest,
    ToolBatch,
    Response,
    Recovery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Continue,
    SwitchInput,
}

pub(super) struct BoundaryRequest {
    kind: Boundary,
    can_continue: bool,
    reply: oneshot::Sender<anyhow::Result<Next>>,
}

impl BoundaryRequest {
    pub(super) fn respond(
        self,
        mode: SubmitWhileRunning,
        input_waiting: bool,
        deliver: impl FnOnce() -> anyhow::Result<()>,
    ) {
        let next = if self.kind != Boundary::FirstRequest
            && mode == SubmitWhileRunning::Insert
            && input_waiting
        {
            Ok(Next::SwitchInput)
        } else if self.can_continue && self.kind != Boundary::Recovery {
            deliver().map(|()| Next::Continue)
        } else {
            Ok(Next::Continue)
        };
        let _ = self.reply.send(next);
    }
}

#[derive(Default)]
pub(crate) struct TurnUpdates {
    pub(super) user_shell: bool,
    background: bool,
    results: Vec<SubagentRunSummary>,
}

impl TurnUpdates {
    pub(crate) fn deliver(&mut self, result: Option<SubagentRunSummary>) {
        self.background = true;
        self.results.extend(result);
    }

    fn changed(&self) -> bool {
        self.user_shell || self.background
    }
}

#[derive(Clone)]
pub(crate) struct TurnBoundaries {
    requests: mpsc::UnboundedSender<BoundaryRequest>,
    initial_delivery: bool,
    cancel: watch::Sender<bool>,
}

impl TurnBoundaries {
    pub(super) fn interrupt(&self) -> bool {
        self.cancel.send(true).is_ok()
    }

    pub(super) fn interrupted(&self) -> bool {
        *self.cancel.borrow()
    }

    pub(super) fn channel(
        initial_delivery: bool,
    ) -> (Self, mpsc::UnboundedReceiver<BoundaryRequest>) {
        let (requests, receiver) = mpsc::unbounded_channel();
        (
            Self {
                requests,
                initial_delivery,
                cancel: watch::channel(false).0,
            },
            receiver,
        )
    }
}

pub(crate) struct Scheduler<'a> {
    updates: &'a Mutex<TurnUpdates>,
    members: Option<Arc<dyn SubagentDelegate>>,
    redactor: Option<Arc<crate::session::redact::Redactor>>,
    boundaries: Option<TurnBoundaries>,
    max_iterations: usize,
    max_tool_calls: Option<usize>,
    max_recovery_attempts: usize,
}

#[derive(Debug, Default)]
pub(crate) struct TurnProgress {
    pub iterations: usize,
    pub tool_calls: usize,
    pub recovery_attempts: usize,
}

pub(crate) async fn run_turn<F, E, A, Dfut, Efut, Afut>(
    agent: &mut Agent,
    mut user_content: UserMessageContent,
    updates: &Mutex<TurnUpdates>,
    boundaries: Option<TurnBoundaries>,
    mut on_delta: F,
    mut on_event: E,
    mut approve: A,
    mut record_member: impl FnMut(&UserMessageContent, TurnStartedEvent) -> anyhow::Result<()> + Send,
) -> anyhow::Result<String>
where
    F: FnMut(&str) -> Dfut + Send,
    E: FnMut(AgentEvent) -> Efut + Send,
    A: FnMut(PermissionRequest) -> Afut + Send,
    Dfut: Future<Output = anyhow::Result<()>> + Send,
    Efut: Future<Output = anyhow::Result<()>> + Send,
    Afut: Future<Output = anyhow::Result<PermissionApproval>> + Send,
{
    loop {
        let route = agent.resolved_model_route().cloned().ok_or_else(|| {
            anyhow::anyhow!("normal agent turns require an installed resolved model route")
        })?;
        let mut scheduler = Scheduler::new(
            &route,
            agent.max_iterations_limit().unwrap_or(usize::MAX),
            agent.max_tool_calls_limit(),
            updates,
        );
        scheduler.boundaries = boundaries.clone();
        scheduler.members = agent.subagent_delegate();
        scheduler.redactor = agent.redactor();
        let turn = AgentTurnContext::begin(agent, user_content)?;
        if agent.starts_from_member_wakeup() {
            let updates = scheduler.take_updates()?;
            if updates.changed() {
                agent.apply_delivered_results(&updates.results)?;
            }
        }
        let context = ModelTurnContext::new(
            &route,
            agent.fake_context_for(&route.protocol_id),
            agent.session_id(),
        );
        let mut driver = AgentTurnDriver::new(
            agent,
            route.clone(),
            &mut on_delta,
            &mut on_event,
            &mut approve,
        )?;
        scheduler.run(context, turn, &mut driver).await?;
        let reply = driver.into_reply();
        if boundaries.as_ref().is_some_and(TurnBoundaries::interrupted) {
            return Ok(reply);
        }
        let Some(message) = agent.take_member_message()? else {
            return Ok(reply);
        };
        agent.reload_runtime_snapshot_from_provider()?;
        user_content = agent
            .prepare_user_content(UserMessageContent::from_agent(message))
            .await?;
        agent.begin_turn(|start| record_member(&user_content, start))?;
    }
}

impl<'a> Scheduler<'a> {
    pub(crate) fn new(
        route: &ResolvedModelRoute,
        max_iterations: usize,
        max_tool_calls: Option<usize>,
        updates: &'a Mutex<TurnUpdates>,
    ) -> Self {
        let max_recovery_attempts = route
            .retry
            .as_ref()
            .filter(|retry| retry.enabled)
            .map_or(0, |retry| retry.max_recovery_attempts);
        Self {
            updates,
            members: None,
            redactor: None,
            boundaries: None,
            max_iterations,
            max_tool_calls,
            max_recovery_attempts,
        }
    }

    fn member_waiting(&self) -> Result<bool, ModelFailure> {
        match &self.members {
            Some(delegate) => delegate.has_user_message().map_err(finish_failure),
            None => Ok(false),
        }
    }

    fn take_updates(&self) -> anyhow::Result<TurnUpdates> {
        let mut updates = std::mem::take(
            &mut *self
                .updates
                .lock()
                .map_err(|_| anyhow::anyhow!("turn continuation queue poisoned"))?,
        );
        if let Some(delegate) = &self.members {
            for result in delegate.take_completed(self.redactor.clone())? {
                updates.deliver(Some(result));
            }
        }
        Ok(updates)
    }

    fn apply_updates(&self, driver: &mut dyn AgentIterationDriver) -> Result<bool, ModelFailure> {
        let updates = self.take_updates().map_err(finish_failure)?;
        if updates.changed() {
            driver.apply_delivered_results(&updates.results)?;
        }
        Ok(updates.background)
    }

    async fn decide(&self, kind: Boundary, can_continue: bool) -> anyhow::Result<Next> {
        let Some(boundaries) = &self.boundaries else {
            return Ok(Next::Continue);
        };
        let (reply, decision) = oneshot::channel();
        boundaries
            .requests
            .send(BoundaryRequest {
                kind,
                can_continue,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("session ended before iteration decision"))?;
        decision.await?
    }

    pub(crate) async fn run(
        &self,
        mut context: ModelTurnContext<'_>,
        mut turn: AgentTurnContext,
        driver: &mut dyn AgentIterationDriver,
    ) -> anyhow::Result<TurnProgress> {
        let mut progress = TurnProgress::default();
        loop {
            if progress.iterations >= self.max_iterations {
                return Err(
                    ModelFailure::new(FailurePhase::Finish, FailureKind::InvalidRequest)
                        .with_code("max_iterations")
                        .into(),
                );
            }
            if progress.iterations == 0
                && self
                    .boundaries
                    .as_ref()
                    .is_some_and(|boundaries| boundaries.initial_delivery)
            {
                self.decide(Boundary::FirstRequest, true).await?;
                self.apply_updates(driver)?;
            }
            let remaining_tools = self
                .max_tool_calls
                .map(|limit| limit.saturating_sub(progress.tool_calls));
            let can_continue = progress.iterations + 1 < self.max_iterations;
            let iteration = run_iteration(
                &mut context,
                &mut turn,
                driver,
                progress.iterations,
                remaining_tools,
                can_continue && progress.recovery_attempts < self.max_recovery_attempts,
            );
            let outcome = if let Some(boundaries) = &self.boundaries {
                let mut cancel = boundaries.cancel.subscribe();
                tokio::select! {
                    biased;
                    _ = cancel.changed() => None,
                    result = iteration => Some(result?),
                }
            } else {
                Some(iteration.await?)
            };
            let Some(outcome) = outcome else {
                driver.interrupt_iteration(&context.interrupt()?).await?;
                return Ok(progress);
            };
            progress.iterations += 1;
            match outcome {
                AgentIterationOutcome::ResponseCompleted {
                    terminal,
                    tool_calls,
                } => {
                    progress.tool_calls = progress.tool_calls.saturating_add(tool_calls);
                    let next = self.decide(Boundary::Response, can_continue).await?;
                    driver.report_terminal(terminal).await?;
                    if self.member_waiting()? {
                        driver.finish_handoff().await?;
                    } else if can_continue
                        && next == Next::Continue
                        && self.apply_updates(driver)?
                    {
                        continue;
                    } else {
                        driver.finalize().await?;
                    }
                    return Ok(progress);
                }
                AgentIterationOutcome::ToolBatchCompleted { tool_calls } => {
                    progress.tool_calls = progress.tool_calls.saturating_add(tool_calls);
                    if self.member_waiting()?
                        || self.decide(Boundary::ToolBatch, can_continue).await?
                            == Next::SwitchInput
                    {
                        driver.finish_handoff().await?;
                        return Ok(progress);
                    }
                    if can_continue {
                        self.apply_updates(driver)?;
                    }
                }
                AgentIterationOutcome::StreamInterrupted {
                    tool_calls,
                    continuation,
                } => {
                    progress.tool_calls = progress.tool_calls.saturating_add(tool_calls);
                    if self.decide(Boundary::Recovery, can_continue).await? == Next::SwitchInput {
                        driver.finish_handoff().await?;
                        return Ok(progress);
                    }
                    driver.commit_recovery(continuation).await?;
                    self.apply_updates(driver)?;
                    progress.recovery_attempts += 1;
                }
            }
        }
    }
}

fn finish_failure(error: anyhow::Error) -> ModelFailure {
    ModelFailure::new(FailurePhase::Finish, FailureKind::Internal).with_detail(error.to_string())
}
