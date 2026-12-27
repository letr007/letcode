use super::super::fixture::FakeRequestContext;
use super::{
    AttemptAccumulator, FakeRequestDecorator, ModelAttemptError, ModelAttemptObserver,
    ModelAttemptResult, ModelAttemptSnapshot, ModelFailure, ModelPreparedRequest,
    ModelRequestInput, ModelRuntime, PreparedRequestInspection, ResolvedModelRoute,
    TurnLocalResponsesTransport,
};
use std::sync::Arc;

pub(crate) struct ModelTurnContext<'route> {
    pub(super) route: &'route ResolvedModelRoute,
    pub(super) runtime: ModelRuntime,
    pub(super) attempt: AttemptAccumulator,
    decorator: Option<FakeRequestDecorator>,
    responses: Option<ResponsesContext>,
}

struct ResponsesContext {
    transport: Arc<TurnLocalResponsesTransport>,
    inspection: Option<PreparedRequestInspection>,
    assistant_frontier: Option<u64>,
}

#[derive(Clone, Copy)]
pub(crate) enum ModelPromptSourceKind {
    Assistant,
    ToolOutput,
    InternalContinuation,
}

#[derive(Clone, Copy)]
pub(crate) struct ModelPromptSource {
    pub kind: ModelPromptSourceKind,
    pub start_sequence: u64,
    pub end_sequence: u64,
}

impl<'route> ModelTurnContext<'route> {
    pub(crate) fn new(
        route: &'route ResolvedModelRoute,
        fake: Option<FakeRequestContext>,
        session_id: Option<&str>,
    ) -> Self {
        let responses = (route.protocol_id.as_str() == "responses" && route.websocket).then(|| {
            ResponsesContext {
                transport: Arc::new(TurnLocalResponsesTransport::new()),
                inspection: None,
                assistant_frontier: None,
            }
        });
        let runtime = if let Some(context) = &responses {
            ModelRuntime::new(context.transport.clone())
        } else {
            let chatgpt = route
                .chatgpt
                .as_ref()
                .zip(session_id)
                .map(|(account, id)| crate::model::chatgpt::TurnRouting::new(account, id));
            ModelRuntime::new(Arc::new(super::ResolvedProviderTransport { chatgpt }))
        };
        let decorator = fake.and_then(|context| {
            FakeRequestDecorator::new(
                context.profile(),
                &route.protocol_id,
                context,
                responses.is_some(),
            )
            .ok()
        });
        Self {
            route,
            runtime,
            attempt: AttemptAccumulator::default(),
            decorator,
            responses,
        }
    }

    #[cfg(test)]
    pub(super) fn with_runtime(route: &'route ResolvedModelRoute, runtime: ModelRuntime) -> Self {
        Self {
            route,
            runtime,
            attempt: AttemptAccumulator::default(),
            decorator: None,
            responses: None,
        }
    }

    pub(crate) fn prepare(
        &self,
        input: &ModelRequestInput,
        stable_input: Option<&ModelRequestInput>,
        restore: Option<Arc<dyn super::ModelOutputRestorer>>,
    ) -> Result<ModelPreparedRequest<'route>, ModelFailure> {
        ModelRuntime::prepare(
            self.route,
            input,
            stable_input,
            self.decorator.as_ref(),
            restore,
        )
    }

    pub(crate) fn interrupt(&mut self) -> Result<ModelAttemptSnapshot, ModelFailure> {
        let mut attempt = std::mem::take(&mut self.attempt);
        for event in attempt.flush_restore(None) {
            attempt.consume_observed(event)?;
        }
        Ok(attempt.snapshot())
    }

    pub(crate) async fn execute(
        &mut self,
        request: ModelPreparedRequest<'route>,
        driver: &mut dyn ModelAttemptObserver,
        iteration: usize,
    ) -> Result<ModelAttemptResult, ModelAttemptError<anyhow::Error>> {
        if let Some(context) = &mut self.responses {
            let boundary = context
                .inspection
                .take()
                .zip(context.assistant_frontier.take())
                .and_then(|(previous, frontier)| {
                    incremental_prompt_unit_start(request.inspection(), &previous, frontier, |id| {
                        driver.prompt_source(id)
                    })
                });
            if let Some(start) = boundary {
                context.transport.set_next_prompt_unit_start(start).await;
            } else {
                context.transport.reset_chain().await;
            }
        }
        let result = self.execute_with_retries(&request, driver, iteration).await;
        if result.is_err() {
            self.reset_chain().await;
        } else if let Some(context) = &mut self.responses {
            context.inspection = Some(request.inspection);
        }
        result
    }

    pub(crate) async fn assistant_committed(
        &mut self,
        recorded: bool,
        driver: &mut dyn ModelAttemptObserver,
    ) {
        if let Some(context) = &mut self.responses {
            context.assistant_frontier = recorded.then(|| driver.assistant_frontier()).flatten();
            if context.assistant_frontier.is_none() {
                self.reset_chain().await;
            }
        }
    }

    pub(crate) async fn reset_chain(&mut self) {
        if let Some(context) = &mut self.responses {
            context.inspection = None;
            context.assistant_frontier = None;
            context.transport.reset_chain().await;
        }
    }
}

fn incremental_prompt_unit_start(
    current: &PreparedRequestInspection,
    previous: &PreparedRequestInspection,
    assistant_frontier: u64,
    source: impl Fn(&str) -> Option<ModelPromptSource>,
) -> Option<usize> {
    let previous_len = previous.prompt_units.len();
    if current.request_shape != previous.request_shape
        || current.prompt_units.len() <= previous_len
        || current.prompt_units[..previous_len] != previous.prompt_units[..]
    {
        return None;
    }

    let mut last_span_end = assistant_frontier;
    let mut first_new_index = None;
    for (offset, unit) in current.prompt_units[previous_len..].iter().enumerate() {
        let [id] = unit.semantic_segment_ids.as_slice() else {
            return None;
        };
        let segment = source(id)?;
        if segment.end_sequence <= assistant_frontier {
            if first_new_index.is_some()
                || !matches!(segment.kind, ModelPromptSourceKind::Assistant)
            {
                return None;
            }
            continue;
        }
        if segment.start_sequence <= last_span_end
            || !matches!(
                segment.kind,
                ModelPromptSourceKind::ToolOutput | ModelPromptSourceKind::InternalContinuation
            )
        {
            return None;
        }
        first_new_index.get_or_insert(previous_len + offset);
        last_span_end = segment.end_sequence;
    }
    first_new_index
}

#[cfg(test)]
#[path = "../../../tests/internal/model/runtime/context_tests.rs"]
mod tests;
