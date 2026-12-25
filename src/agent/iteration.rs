use super::AgentTurnContext;
use crate::model::runtime::{
    ModelAttemptError, ModelAttemptObserver, ModelAttemptSnapshot, ModelPreparedRequest,
    ModelToolCall, ModelTurnContext, retryable_failure,
};
use crate::model::{FailureKind, FailurePhase, ModelFailure, ModelMessage, TerminalStatus};
use async_trait::async_trait;

#[async_trait]
pub(crate) trait AgentIterationDriver: ModelAttemptObserver {
    async fn prepare_iteration<'route>(
        &mut self,
        context: &ModelTurnContext<'route>,
        turn: &mut AgentTurnContext,
        iteration: usize,
    ) -> Result<ModelPreparedRequest<'route>, ModelFailure>;

    async fn commit_before_first_send(
        &mut self,
        _turn: &mut AgentTurnContext,
        _iteration: usize,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn reconcile_pending_tools(&mut self) -> Result<(), ModelFailure> {
        Ok(())
    }

    fn take_recovered_tool_calls(&mut self) -> usize {
        0
    }

    async fn abort_iteration(
        &mut self,
        _partial: &ModelAttemptSnapshot,
    ) -> Result<(), ModelFailure> {
        self.reconcile_pending_tools().await
    }

    async fn reject_tool_batch(
        &mut self,
        _partial: &ModelAttemptSnapshot,
        _failure: &ModelFailure,
    ) -> Result<(), ModelFailure> {
        Ok(())
    }

    async fn persist_assistant(&mut self, assistant: &ModelMessage) -> Result<bool, ModelFailure>;

    async fn persist_partial_assistant(
        &mut self,
        assistant: &ModelMessage,
    ) -> Result<(), ModelFailure> {
        self.persist_assistant(assistant).await.map(|_| ())
    }

    async fn execute_tools(&mut self, tools: &[ModelToolCall]) -> Result<(), ModelFailure>;

    fn has_member_message(&self) -> Result<bool, ModelFailure> {
        Ok(false)
    }

    async fn recover_iteration(
        &mut self,
        partial: &ModelAttemptSnapshot,
        failure: &ModelFailure,
    ) -> Result<String, ModelFailure>;

    async fn commit_recovery(&mut self, continuation: String) -> Result<(), ModelFailure>;

    async fn refresh_continuations(&mut self) -> Result<(), ModelFailure>;

    async fn finish_handoff(&mut self) -> Result<(), ModelFailure>;

    async fn after_assistant_persisted(
        &mut self,
        _terminal: TerminalStatus,
        _allow_background: bool,
    ) -> Result<AgentContinuation, ModelFailure> {
        Ok(AgentContinuation::Finalize)
    }

    async fn finalize(&mut self) -> Result<(), ModelFailure>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgentContinuation {
    Continue,
    Handoff,
    Finalize,
}

pub(super) fn failure_with_cleanup(failure: ModelFailure, cleanup: ModelFailure) -> ModelFailure {
    let detail = failure.detail().to_owned();
    let cleanup_detail = if cleanup.detail().is_empty() {
        cleanup.to_string()
    } else {
        cleanup.detail().to_owned()
    };
    let combined = if detail.is_empty() {
        format!("pending tool cleanup failed: {cleanup_detail}")
    } else {
        format!("{detail}; pending tool cleanup failed: {cleanup_detail}")
    };
    failure.with_detail(combined)
}

pub(crate) enum AgentIterationOutcome {
    ResponseCompleted(TerminalStatus),
    ToolBatchCompleted {
        tool_calls: usize,
        handoff: bool,
    },
    StreamInterrupted {
        tool_calls: usize,
        continuation: String,
    },
}

pub(crate) async fn run_iteration(
    context: &mut ModelTurnContext<'_>,
    turn: &mut AgentTurnContext,
    driver: &mut dyn AgentIterationDriver,
    iteration: usize,
    remaining_tools: Option<usize>,
    can_recover: bool,
) -> anyhow::Result<AgentIterationOutcome> {
    let request = driver.prepare_iteration(context, turn, iteration).await?;
    driver.attempt_started(iteration, 1).await?;
    driver.commit_before_first_send(turn, iteration).await?;
    let result = match context.execute(request, driver, iteration).await {
        Ok(result) => result,
        Err(ModelAttemptError::Model(error))
            if can_recover
                && error.partial.side_effects.observable()
                && retryable_failure(&error.failure) =>
        {
            let continuation = driver
                .recover_iteration(&error.partial, &error.failure)
                .await?;
            let tool_calls = driver.take_recovered_tool_calls();
            if remaining_tools.is_some_and(|limit| tool_calls > limit) {
                return Err(tool_limit_failure().into());
            }
            return Ok(AgentIterationOutcome::StreamInterrupted {
                tool_calls,
                continuation,
            });
        }
        Err(ModelAttemptError::Observer { mut error, partial }) => {
            if let Err(cleanup) = driver.abort_iteration(&partial).await {
                error = error.context(format!(
                    "pending tool cleanup failed: {cleanup} {}",
                    cleanup.detail()
                ));
            }
            return Err(error);
        }
        Err(ModelAttemptError::Model(error)) => {
            return Err(abort_iteration(driver, &error.partial, error.failure)
                .await
                .into());
        }
    };

    let tool_calls = result.snapshot.tools.len();
    if result.terminal == TerminalStatus::ToolUse
        && remaining_tools.is_some_and(|limit| tool_calls > limit)
    {
        let failure = tool_limit_failure();
        context.reset_chain().await;
        if let Err(cleanup) = driver.reject_tool_batch(&result.snapshot, &failure).await {
            return Err(failure_with_cleanup(failure, cleanup).into());
        }
        return Err(failure.into());
    }

    match driver.persist_assistant(&result.snapshot.assistant).await {
        Ok(recorded) => context.assistant_committed(recorded, driver).await,
        Err(error) => {
            context.reset_chain().await;
            return Err(abort_iteration(driver, &result.snapshot, error)
                .await
                .into());
        }
    }
    if result.terminal == TerminalStatus::ToolUse {
        if let Err(error) = driver.execute_tools(&result.snapshot.tools).await {
            context.reset_chain().await;
            return Err(abort_iteration(driver, &result.snapshot, error)
                .await
                .into());
        }
        return Ok(AgentIterationOutcome::ToolBatchCompleted {
            tool_calls,
            handoff: driver.has_member_message()?,
        });
    }
    Ok(AgentIterationOutcome::ResponseCompleted(result.terminal))
}

async fn abort_iteration(
    driver: &mut dyn AgentIterationDriver,
    partial: &ModelAttemptSnapshot,
    failure: ModelFailure,
) -> ModelFailure {
    match driver.abort_iteration(partial).await {
        Ok(()) => failure,
        Err(cleanup) => failure_with_cleanup(failure, cleanup),
    }
}

fn tool_limit_failure() -> ModelFailure {
    ModelFailure::new(FailurePhase::Finish, FailureKind::InvalidRequest).with_code("max_tool_calls")
}
