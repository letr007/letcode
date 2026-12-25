use crate::agent::AgentTurnContext;
use crate::agent::iteration::{
    AgentContinuation, AgentIterationDriver, AgentIterationOutcome, run_iteration,
};
use crate::model::runtime::ModelTurnContext;
use crate::model::{FailureKind, FailurePhase, ModelFailure, ResolvedModelRoute};

pub(crate) struct Scheduler {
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
            max_iterations,
            max_tool_calls,
            max_recovery_attempts,
        }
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
            let remaining_tools = self
                .max_tool_calls
                .map(|limit| limit.saturating_sub(progress.tool_calls));
            let outcome = run_iteration(
                &mut context,
                &mut turn,
                driver,
                progress.iterations,
                remaining_tools,
                progress.recovery_attempts < self.max_recovery_attempts,
            )
            .await?;
            progress.iterations += 1;
            match outcome {
                AgentIterationOutcome::ResponseCompleted(AgentContinuation::Finalize) => {
                    return Ok(progress);
                }
                AgentIterationOutcome::ResponseCompleted(AgentContinuation::Continue) => {}
                AgentIterationOutcome::ToolBatchCompleted {
                    tool_calls,
                    handoff,
                } => {
                    progress.tool_calls = progress.tool_calls.saturating_add(tool_calls);
                    if handoff {
                        return Ok(progress);
                    }
                }
                AgentIterationOutcome::StreamInterrupted { tool_calls } => {
                    progress.tool_calls = progress.tool_calls.saturating_add(tool_calls);
                    progress.recovery_attempts += 1;
                }
            }
        }
    }
}
