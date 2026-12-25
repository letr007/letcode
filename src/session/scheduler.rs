use crate::agent::iteration::{
    AgentContinuation, AgentIterationDriver, AgentIterationOutcome, run_iteration,
};
use crate::agent::{Agent, AgentEvent, AgentTurnContext, AgentTurnDriver};
use crate::event_store::TurnStartedEvent;
use crate::model::runtime::ModelTurnContext;
use crate::model::{FailureKind, FailurePhase, ModelFailure, ResolvedModelRoute};
use crate::permission::{PermissionApproval, PermissionRequest};
use crate::user_content::UserMessageContent;

use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Boundary {
    FirstRequest,
    ToolBatch,
    Response,
    Recovery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Next {
    Continue,
    SwitchInput,
}

pub(super) struct BoundaryRequest {
    pub kind: Boundary,
    pub can_continue: bool,
    pub reply: oneshot::Sender<anyhow::Result<Next>>,
}

#[derive(Clone)]
pub(crate) struct TurnBoundaries {
    requests: mpsc::UnboundedSender<BoundaryRequest>,
    initial_delivery: bool,
}

impl TurnBoundaries {
    pub(super) fn channel(
        initial_delivery: bool,
    ) -> (Self, mpsc::UnboundedReceiver<BoundaryRequest>) {
        let (requests, receiver) = mpsc::unbounded_channel();
        (
            Self {
                requests,
                initial_delivery,
            },
            receiver,
        )
    }
}

pub(crate) struct Scheduler {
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
        let scheduler = Scheduler::new(
            &route,
            agent.max_iterations_limit().unwrap_or(usize::MAX),
            agent.max_tool_calls_limit(),
        )
        .with_boundaries(boundaries.clone());
        let turn = AgentTurnContext::begin(agent, user_content)?;
        if agent.starts_from_member_wakeup() {
            agent.drain_turn_continuations()?;
        }
        let context = ModelTurnContext::new(&route, agent.fake_context_for(&route.protocol_id));
        let mut driver = AgentTurnDriver::new(
            agent,
            route.clone(),
            &mut on_delta,
            &mut on_event,
            &mut approve,
        )?;
        scheduler.run(context, turn, &mut driver).await?;
        let reply = driver.into_reply();
        let Some(message) = agent.take_member_message()? else {
            return Ok(reply);
        };
        agent.reload_runtime_snapshot_from_provider()?;
        user_content = agent
            .prepare_user_content(UserMessageContent::from(message))
            .await?;
        agent.begin_turn(|start| record_member(&user_content, start))?;
    }
}

impl Scheduler {
    pub(crate) fn new(
        route: &ResolvedModelRoute,
        max_iterations: usize,
        max_tool_calls: Option<usize>,
    ) -> Self {
        let max_recovery_attempts = route
            .retry
            .as_ref()
            .filter(|retry| retry.enabled)
            .map_or(0, |retry| retry.max_recovery_attempts);
        Self {
            boundaries: None,
            max_iterations,
            max_tool_calls,
            max_recovery_attempts,
        }
    }

    pub(crate) fn with_boundaries(mut self, boundaries: Option<TurnBoundaries>) -> Self {
        self.boundaries = boundaries;
        self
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
                driver.refresh_continuations().await?;
            }
            let remaining_tools = self
                .max_tool_calls
                .map(|limit| limit.saturating_sub(progress.tool_calls));
            let can_continue = progress.iterations + 1 < self.max_iterations;
            let outcome = run_iteration(
                &mut context,
                &mut turn,
                driver,
                progress.iterations,
                remaining_tools,
                can_continue && progress.recovery_attempts < self.max_recovery_attempts,
            )
            .await?;
            progress.iterations += 1;
            match outcome {
                AgentIterationOutcome::ResponseCompleted(terminal) => {
                    let next = self.decide(Boundary::Response, can_continue).await?;
                    match driver
                        .after_assistant_persisted(terminal, can_continue && next == Next::Continue)
                        .await?
                    {
                        AgentContinuation::Continue => continue,
                        AgentContinuation::Handoff => driver.finish_handoff().await?,
                        AgentContinuation::Finalize => driver.finalize().await?,
                    }
                    return Ok(progress);
                }
                AgentIterationOutcome::ToolBatchCompleted {
                    tool_calls,
                    handoff,
                } => {
                    progress.tool_calls = progress.tool_calls.saturating_add(tool_calls);
                    if handoff
                        || self.decide(Boundary::ToolBatch, can_continue).await?
                            == Next::SwitchInput
                    {
                        driver.finish_handoff().await?;
                        return Ok(progress);
                    }
                    if can_continue {
                        driver.refresh_continuations().await?;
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
                    driver.refresh_continuations().await?;
                    progress.recovery_attempts += 1;
                }
            }
        }
    }
}
