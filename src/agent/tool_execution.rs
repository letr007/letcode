use crate::agent::audit::is_cancelled_subagent_record;
use crate::agent::events::AgentEvent;
use crate::agent::request_builder::{HistoryItem, HistoryToolCall};
use crate::agent::runtime::Agent;
use crate::observability::{ToolExecutionRecord, ToolExecutionRejection, ToolExecutionStatus};
use crate::projection::workflow_state::TodoItem;
use crate::session::permission::{PermissionApproval, PermissionRequest};
use crate::tool::subagent::{is_subagent_control_tool_name, is_subagent_tool_name};
use crate::tool::{
    ToolExecutionContext, ToolParallelism, ToolResult, is_delegation_path_scoped_tool, names,
};
use anyhow::Result;
use anyhow::anyhow;
use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::future::Future;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::session::authorization::{SessionAuthorizationDenial, SessionAuthorizationRequest};
use crate::tool::{PreparedToolCall, ToolExecution, ToolPreparation, ToolPreparationError};
use crate::tool::{ToolPermissionClass, ToolSubagentCall};

async fn execute_tool_call<E, A, Efut, Afut>(
    agent: &mut Agent,
    call: &HistoryToolCall,
    prepared: ToolPreparation,
    on_event: &mut E,
    approve: &mut A,
) -> Result<PendingToolCall>
where
    E: FnMut(AgentEvent) -> Efut,
    A: FnMut(PermissionRequest) -> Afut,
    Efut: Future<Output = Result<()>>,
    Afut: Future<Output = Result<PermissionApproval>>,
{
    match authorize(agent, call, prepared, approve).await? {
        Preflight::Admitted(prepared) => execute_authorized(agent, call, prepared, on_event).await,
        Preflight::Rejected(record) => Ok(PendingToolCall::completed(call, record)),
    }
}

pub(super) struct PreparedParallelToolCall {
    call: HistoryToolCall,
    pub(super) operation: PreparedToolCall,
    context: ToolExecutionContext,
    permission_generation: u64,
}

struct RunningTool {
    args: Value,
    permission_class: ToolPermissionClass,
    task: JoinHandle<ToolExecutionRecord>,
}

pub(super) struct PendingToolCall {
    call: HistoryToolCall,
    running: Option<RunningTool>,
    record: Option<ToolExecutionRecord>,
    events: VecDeque<AgentEvent>,
    masking: Option<JoinHandle<Result<ToolResult>>>,
}

impl PendingToolCall {
    fn running(
        call: HistoryToolCall,
        args: Value,
        permission_class: ToolPermissionClass,
        task: JoinHandle<ToolExecutionRecord>,
    ) -> Self {
        Self {
            call,
            running: Some(RunningTool {
                args,
                permission_class,
                task,
            }),
            record: None,
            events: VecDeque::new(),
            masking: None,
        }
    }

    fn completed(call: &HistoryToolCall, record: ToolExecutionRecord) -> Self {
        let mut pending = Self {
            call: call.clone(),
            running: None,
            record: None,
            events: VecDeque::new(),
            masking: None,
        };
        pending.receive(record);
        pending
    }

    fn receive(&mut self, record: ToolExecutionRecord) {
        if record.status == ToolExecutionStatus::TimedOut {
            self.events.push_back(AgentEvent::ToolCallCancelled {
                call_id: record.call_id.clone(),
                name: record.tool_name.clone(),
            });
        }
        self.record = Some(record);
    }

    pub(super) fn call_id(&self) -> &str {
        &self.call.call_id
    }

    pub(super) fn cancel(&self) {
        if let Some(running) = &self.running {
            running.task.abort();
        }
    }

    async fn collect(&mut self) {
        let Some(running) = self.running.as_mut() else {
            return;
        };
        let result = (&mut running.task).await;
        let running = self.running.take().expect("polled running tool");
        match result {
            Ok(record) => self.receive(record),
            Err(error) if error.is_cancelled() => {}
            Err(error) => {
                let output = ToolResult::err(
                    &self.call.name,
                    format!("parallel tool task failed: {error}"),
                );
                self.receive(ToolExecutionRecord::new(
                    &self.call,
                    Some(running.args),
                    running.permission_class,
                    ToolExecutionStatus::Executed,
                    None,
                    output,
                ));
            }
        }
    }

    pub(super) async fn join(mut self) -> Result<ToolExecutionRecord> {
        self.collect().await;
        self.record
            .take()
            .ok_or_else(|| anyhow!("parallel tool task cancelled"))
    }

    async fn finish<E, Efut>(
        &mut self,
        agent: &mut Agent,
        on_event: &mut E,
    ) -> Result<Option<ToolExecutionRecord>>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        self.collect().await;
        let Some(record) = self.record.as_mut() else {
            return Ok(None);
        };
        while let Some(event) = self.events.pop_front() {
            match event {
                AgentEvent::TodoSnapshotUpdated { items } => {
                    on_event(AgentEvent::TodoSnapshotUpdated {
                        items: items.clone(),
                    })
                    .await?;
                    agent.runtime_snapshot.workflow.todos = items;
                    agent.invalidate_request_projection();
                }
                event => on_event(event).await?,
            }
        }
        let output = agent
            .prepare_tool_history_output(record, &mut self.masking)
            .await?;
        on_event(AgentEvent::ToolCallFinished {
            call_id: record.call_id.clone(),
            name: record.tool_name.clone(),
            ok: output.ok,
            output,
        })
        .await?;
        let record = self.record.take().expect("reported tool result");
        agent.record_tool_effects(&record);
        Agent::emit_audit_event(
            on_event,
            AgentEvent::ToolExecutionSummary(agent.tool_execution_summary_event(&record)),
            "tool_execution_summary",
        )
        .await;
        Ok(Some(record))
    }

    pub(super) async fn commit<E, Efut>(
        &mut self,
        agent: &mut Agent,
        on_event: &mut E,
    ) -> Result<ToolCallRecordOutcome>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        let Some(record) = self.finish(agent, on_event).await? else {
            return Ok(ToolCallRecordOutcome::Cancelled);
        };
        agent
            .record_tool_call_result(&self.call, record, on_event)
            .await
    }
}

async fn commit_completed<E, Efut>(
    agent: &mut Agent,
    pending: &mut Vec<PendingToolCall>,
    call: PendingToolCall,
    on_event: &mut E,
) -> Result<ToolCallRecordOutcome>
where
    E: FnMut(AgentEvent) -> Efut,
    Efut: Future<Output = Result<()>>,
{
    let index = pending.len();
    pending.push(call);
    let result = pending[index].commit(agent, on_event).await;
    pending.pop();
    result
}

pub(super) async fn prepare(agent: &Agent, call: &HistoryToolCall) -> Result<ToolPreparation> {
    agent
        .tools
        .prepare_call(
            &call.name,
            &call.arguments_json,
            agent.delegation_scope(),
            agent.delegation_mode(),
            &call.call_id,
        )
        .await
}

fn dispatch(
    agent: &Agent,
    prepared: PreparedToolCall,
    context: ToolExecutionContext,
) -> ToolExecution {
    agent.tools.dispatch(prepared, context, |request| {
        let delegate = agent
            .subagent_delegate
            .as_deref()
            .expect("prepared subagent call");
        match request {
            ToolSubagentCall::Launch {
                agent_name,
                invocation,
            } => delegate.run_named(agent, agent_name, invocation),
            ToolSubagentCall::Control(command) => delegate.control(command),
            ToolSubagentCall::Send {
                session_id,
                message,
            } => Box::pin(std::future::ready(delegate.send(
                agent,
                &session_id,
                &message,
            ))),
        }
    })
}

#[cfg(test)]
pub(super) async fn execute_control_for_test(
    agent: &Agent,
    name: &str,
    args: &Value,
) -> Result<ToolResult> {
    let call = HistoryToolCall {
        call_id: name.to_owned(),
        name: name.to_owned(),
        arguments_json: args.to_string(),
    };
    let prepared = prepare(agent, &call).await?;
    match authorize(agent, &call, prepared, &mut |_| {
        std::future::ready(Err(anyhow!("unexpected control approval")))
    })
    .await?
    {
        Preflight::Rejected(record) => Ok(record.output),
        Preflight::Admitted(operation) => {
            Ok(dispatch(agent, operation, ToolExecutionContext::default())
                .run()
                .await)
        }
    }
}

fn authorization_request<'a>(
    call: &'a HistoryToolCall,
    prepared: &'a PreparedToolCall,
) -> SessionAuthorizationRequest<'a> {
    SessionAuthorizationRequest {
        call_id: &call.call_id,
        tool: &call.name,
        args: &prepared.args,
        class: prepared.class,
        resource: prepared.resource.clone(),
        external: prepared.external.as_ref(),
        trusted_artifacts: prepared.trusted_artifacts,
        delegated: prepared.delegated,
    }
}

pub(super) async fn prepare_parallel_tool_call(
    agent: &Agent,
    call: &HistoryToolCall,
    deferred: &mut Option<ToolPreparation>,
) -> Result<Option<PreparedParallelToolCall>> {
    if is_subagent_tool_name(&call.name)
        || agent.tools.parallelism(&call.name) != ToolParallelism::Parallel
        || (agent.delegation_scope().is_some() && is_delegation_path_scoped_tool(&call.name))
    {
        return Ok(None);
    }
    let candidate = prepare(agent, call).await?;
    let ToolPreparation::Ready(prepared) = candidate else {
        *deferred = Some(candidate);
        return Ok(None);
    };
    if prepared.external.is_none()
        && let Some(permission_generation) = agent
            .authorization()
            .direct_generation(&authorization_request(call, &prepared))?
    {
        let context = agent.tool_execution_context_for(&call.name, false)?;
        return Ok(Some(PreparedParallelToolCall {
            call: call.clone(),
            operation: prepared,
            context,
            permission_generation,
        }));
    }
    *deferred = Some(ToolPreparation::Ready(prepared));
    Ok(None)
}

async fn emit_parallel_tool_call_started<E, Efut>(
    agent: &Agent,
    prepared: &PreparedParallelToolCall,
    on_event: &mut E,
) -> Result<()>
where
    E: FnMut(AgentEvent) -> Efut,
    Efut: Future<Output = Result<()>>,
{
    let mut args = prepared.operation.args.clone();
    agent.mask_value_at_creation(&mut args).await?;
    on_event(AgentEvent::ToolCallStarted {
        call_id: prepared.call.call_id.clone(),
        name: prepared.call.name.clone(),
        args,
    })
    .await
}

fn spawn_prepared_parallel_tool_call(
    agent: &Agent,
    prepared: PreparedParallelToolCall,
) -> PendingToolCall {
    let timeout_secs = agent.tool_timeout_secs();
    let call = prepared.call;
    let permission_class = prepared.operation.class;
    let task_args = prepared.operation.args.clone();
    let args = task_args.clone();
    let execution = dispatch(agent, prepared.operation, prepared.context);
    let task_call = call.clone();
    let task = tokio::spawn(async move {
        let tool_timeout = non_shell_tool_timeout_secs(timeout_secs, &task_call.name);
        let started = Instant::now();
        let output = if let Some(timeout_secs) = tool_timeout {
            match tokio::time::timeout(Duration::from_secs(timeout_secs), execution.run()).await {
                Ok(output) => output,
                Err(_) => timed_out_tool_result(&task_call.name, timeout_secs),
            }
        } else {
            execution.run().await
        };
        let duration = started.elapsed();
        let status = if output
            .data
            .as_ref()
            .and_then(|data| data.get("status"))
            .and_then(Value::as_str)
            == Some("timed_out")
        {
            ToolExecutionStatus::TimedOut
        } else {
            ToolExecutionStatus::Executed
        };
        ToolExecutionRecord::new(
            &task_call,
            Some(task_args),
            permission_class,
            status,
            None,
            output,
        )
        .with_duration(duration)
    });

    PendingToolCall::running(call, args, permission_class, task)
}

impl Drop for PendingToolCall {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) async fn start_parallel_tool_call<E, Efut>(
    agent: &Agent,
    call: &HistoryToolCall,
    deferred: &mut Option<ToolPreparation>,
    on_event: &mut E,
) -> Result<Option<PendingToolCall>>
where
    E: FnMut(AgentEvent) -> Efut,
    Efut: Future<Output = Result<()>>,
{
    let Some(prepared) = prepare_parallel_tool_call(agent, call, deferred).await? else {
        return Ok(None);
    };
    emit_parallel_tool_call_started(agent, &prepared, on_event).await?;
    let request = authorization_request(&prepared.call, &prepared.operation);
    if agent.authorization().direct_generation(&request)? != Some(prepared.permission_generation) {
        on_event(AgentEvent::ToolCallCancelled {
            call_id: prepared.call.call_id.clone(),
            name: prepared.call.name.clone(),
        })
        .await?;
        return Err(anyhow!(
            "parallel permission preflight changed for '{}'",
            prepared.call.name
        ));
    }
    Ok(Some(spawn_prepared_parallel_tool_call(agent, prepared)))
}

pub(super) async fn execute_parallel_tool_call_batch<E, Efut>(
    agent: &mut Agent,
    prepared: Vec<PreparedParallelToolCall>,
    pending: &mut Vec<PendingToolCall>,
    on_event: &mut E,
) -> Result<()>
where
    E: FnMut(AgentEvent) -> Efut,
    Efut: Future<Output = Result<()>>,
{
    let permission_generation = prepared
        .first()
        .map(|call| call.permission_generation)
        .unwrap_or_default();
    if prepared
        .iter()
        .any(|call| call.permission_generation != permission_generation)
    {
        return Err(anyhow::anyhow!("parallel permission preflight changed"));
    }

    // Do not expose any call as started until every call in this batch has
    // completed structural and permission preflight successfully.
    for (index, call) in prepared.iter().enumerate() {
        if let Err(error) = emit_parallel_tool_call_started(agent, call, on_event).await {
            cancel_parallel_calls_best_effort(
                prepared[..=index]
                    .iter()
                    .map(|call| (call.call.call_id.clone(), call.call.name.clone()))
                    .collect(),
                on_event,
            )
            .await;
            return Err(error);
        }
    }

    let changed_permission_call = agent.authorization().first_revoked(
        permission_generation,
        prepared
            .iter()
            .map(|item| authorization_request(&item.call, &item.operation)),
    )?;
    if let Some(call_name) = changed_permission_call {
        cancel_parallel_calls_best_effort(
            prepared
                .iter()
                .map(|call| (call.call.call_id.clone(), call.call.name.clone()))
                .collect(),
            on_event,
        )
        .await;
        return Err(anyhow::anyhow!(
            "parallel permission preflight changed for '{call_name}'"
        ));
    }

    let start = pending.len();
    pending.extend(
        prepared
            .into_iter()
            .map(|item| spawn_prepared_parallel_tool_call(agent, item)),
    );
    join_all(pending[start..].iter_mut().map(PendingToolCall::collect)).await;
    Ok(())
}

pub(super) async fn cancel_parallel_calls_best_effort<E, Efut>(
    calls: Vec<(String, String)>,
    on_event: &mut E,
) where
    E: FnMut(AgentEvent) -> Efut,
    Efut: Future<Output = Result<()>>,
{
    for (call_id, name) in calls {
        let _ = on_event(AgentEvent::ToolCallCancelled { call_id, name }).await;
    }
}

enum Preflight {
    Admitted(PreparedToolCall),
    Rejected(ToolExecutionRecord),
}

pub(super) async fn execute_subagent_tool_call_batch<E, A, Efut, Afut>(
    agent: &mut Agent,
    calls: &[HistoryToolCall],

    pending: &mut Vec<PendingToolCall>,
    on_event: &mut E,
    approve: &mut A,
) -> Result<()>
where
    E: FnMut(AgentEvent) -> Efut,
    A: FnMut(PermissionRequest) -> Afut,
    Efut: Future<Output = Result<()>>,
    Afut: Future<Output = Result<PermissionApproval>>,
{
    let mut admitted = Vec::with_capacity(calls.len());
    for call in calls {
        match preflight_subagent_tool_call(agent, call, approve).await? {
            Preflight::Admitted(prepared) => admitted.push((call, prepared)),
            Preflight::Rejected(record) => {
                commit_completed(
                    agent,
                    pending,
                    PendingToolCall::completed(call, record),
                    on_event,
                )
                .await?;
            }
        }
    }
    for (call, prepared) in &admitted {
        let mut masked_args = prepared.args.clone();
        agent.mask_value_at_creation(&mut masked_args).await?;
        on_event(AgentEvent::ToolCallStarted {
            call_id: call.call_id.clone(),
            name: call.name.clone(),
            args: masked_args,
        })
        .await?;
    }
    let mut running = FuturesUnordered::new();
    let mut unfinished = Vec::with_capacity(admitted.len());
    for (call, prepared) in admitted {
        unfinished.push((call.call_id.clone(), call.name.clone()));
        let args = prepared.args.clone();
        let class = prepared.class;
        let started = Instant::now();
        let task = dispatch(agent, prepared, ToolExecutionContext::default());
        running.push(async move {
            let output = task.run().await;
            let record = ToolExecutionRecord::new(
                call,
                Some(args),
                class,
                ToolExecutionStatus::Executed,
                None,
                output,
            )
            .with_duration(started.elapsed());
            (call, record)
        });
    }
    let mut cancellation = None;
    while let Some((call, record)) = running.next().await {
        unfinished.retain(|(call_id, _)| call_id != &call.call_id);
        match commit_completed(
            agent,
            pending,
            PendingToolCall::completed(call, record),
            on_event,
        )
        .await
        {
            Ok(ToolCallRecordOutcome::Completed) => {}
            Ok(ToolCallRecordOutcome::Cancelled) => {
                if cancellation.is_none() {
                    cancellation = Some(anyhow!("{} cancelled", call.name));
                }
            }
            Err(error) => {
                drop(running);
                cancel_parallel_calls_best_effort(unfinished, on_event).await;
                return Err(error);
            }
        }
    }
    match cancellation {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

async fn preflight_subagent_tool_call<A, Afut>(
    agent: &mut Agent,
    call: &HistoryToolCall,
    approve: &mut A,
) -> Result<Preflight>
where
    A: FnMut(PermissionRequest) -> Afut,
    Afut: Future<Output = Result<PermissionApproval>>,
{
    let prepared = prepare(agent, call).await?;
    authorize(agent, call, prepared, approve).await
}

async fn authorize<A, Afut>(
    agent: &Agent,
    call: &HistoryToolCall,
    preparation: ToolPreparation,
    approve: &mut A,
) -> Result<Preflight>
where
    A: FnMut(PermissionRequest) -> Afut,
    Afut: Future<Output = Result<PermissionApproval>>,
{
    let prepared = match preparation {
        ToolPreparation::Ready(prepared) => prepared,
        ToolPreparation::Rejected { args, class, error } => {
            let (rejection, message) = match error {
                ToolPreparationError::InvalidJson(error) => {
                    warn!(tool_name = %call.name, call_id = %call.call_id, error = %error, raw_arguments = %call.arguments_json, "invalid tool call JSON arguments");
                    (
                        Some(ToolExecutionRejection::InvalidJsonArguments),
                        format!(
                            "invalid JSON arguments: {error}; raw: {}",
                            call.arguments_json
                        ),
                    )
                }
                ToolPreparationError::Unavailable => {
                    (None, format!("unknown or unavailable tool: {}", call.name))
                }
                ToolPreparationError::Scope(message) => {
                    (Some(ToolExecutionRejection::ToolScopeDenied), message)
                }
                ToolPreparationError::Delegation(message) => {
                    (Some(ToolExecutionRejection::DelegationScopeDenied), message)
                }
                ToolPreparationError::Target(error) => (None, error.to_string()),
            };
            return Ok(Preflight::Rejected(ToolExecutionRecord::new(
                call,
                args,
                class,
                ToolExecutionStatus::Rejected,
                rejection,
                ToolResult::err(&call.name, message),
            )));
        }
    };
    let request = authorization_request(call, &prepared);
    if let Some(denial) = agent
        .authorization()
        .authorize_call(agent, request, approve)
        .await?
    {
        return Ok(Preflight::Rejected(denied_record(
            call,
            prepared.args,
            prepared.class,
            denial,
        )));
    }
    Ok(Preflight::Admitted(prepared))
}

async fn execute_authorized<E, Efut>(
    agent: &mut Agent,
    call: &HistoryToolCall,
    prepared: PreparedToolCall,
    on_event: &mut E,
) -> Result<PendingToolCall>
where
    E: FnMut(AgentEvent) -> Efut,
    Efut: Future<Output = Result<()>>,
{
    let permission_class = prepared.class;
    let mut masked_args = prepared.args.clone();
    agent.mask_value_at_creation(&mut masked_args).await?;
    on_event(AgentEvent::ToolCallStarted {
        call_id: call.call_id.clone(),
        name: call.name.clone(),
        args: masked_args,
    })
    .await?;
    let context = agent.tool_execution_context_for(&call.name, prepared.external.is_some())?;
    let args = prepared.args.clone();
    let (delta_tx, mut delta_rx) = tokio::sync::mpsc::unbounded_channel();
    let timeout_secs = non_shell_tool_timeout_secs(agent.tool_timeout_secs(), &call.name);
    let started = Instant::now();
    let execution = dispatch(agent, prepared, context);
    let output = {
        let emit_tx = delta_tx;
        let mut emit = move |stream, chunk| {
            emit_tx
                .send((stream, chunk))
                .map_err(|_| anyhow::anyhow!("tool output receiver closed"))
        };
        let output = execution.run_streaming(&mut emit);
        tokio::pin!(output);
        if let Some(timeout_secs) = timeout_secs {
            let timeout_sleep = tokio::time::sleep(Duration::from_secs(timeout_secs));
            tokio::pin!(timeout_sleep);

            loop {
                tokio::select! {
                    output = &mut output => break Ok(output),
                    Some((stream, chunk)) = delta_rx.recv() => {
                        on_event(AgentEvent::ToolOutputDelta {
                            call_id: call.call_id.clone(),
                            stream,
                            chunk,
                        })
                        .await?;
                    }
                    _ = &mut timeout_sleep => break Err(timeout_secs),
                }
            }
        } else {
            let output = loop {
                tokio::select! {
                    output = &mut output => break output,
                    Some((stream, chunk)) = delta_rx.recv() => {
                        on_event(AgentEvent::ToolOutputDelta {
                            call_id: call.call_id.clone(),
                            stream,
                            chunk,
                        })
                        .await?;
                    }
                }
            };
            Ok(output)
        }
    };
    let duration = started.elapsed();

    let (status, output) = match output {
        Ok(output) => (ToolExecutionStatus::Executed, output),
        Err(timeout) => (
            ToolExecutionStatus::TimedOut,
            timed_out_tool_result(&call.name, timeout),
        ),
    };
    let todos = if output.ok && call.name == names::TOOL_WORKFLOW_TODOS {
        Some(serde_json::from_value::<WorkflowTodosPayload>(args.clone())?.items)
    } else {
        None
    };
    let record = ToolExecutionRecord::new(call, Some(args), permission_class, status, None, output)
        .with_duration(duration);
    let mut pending = PendingToolCall::completed(call, record);
    while let Ok((stream, chunk)) = delta_rx.try_recv() {
        pending.events.push_back(AgentEvent::ToolOutputDelta {
            call_id: call.call_id.clone(),
            stream,
            chunk,
        });
    }
    if let Some(items) = todos {
        pending
            .events
            .push_back(AgentEvent::TodoSnapshotUpdated { items });
    }
    Ok(pending)
}

fn denied_record(
    call: &HistoryToolCall,
    args: Value,
    class: ToolPermissionClass,
    denial: SessionAuthorizationDenial,
) -> ToolExecutionRecord {
    use ToolExecutionRejection as Rejection;
    let (rejection, message) = match denial {
        SessionAuthorizationDenial::Policy => (
            Rejection::PermissionDeniedByPolicy,
            "permission denied by current mode".to_owned(),
        ),
        SessionAuthorizationDenial::User => (
            Rejection::PermissionDeniedByUser,
            "user denied permission".to_owned(),
        ),
        SessionAuthorizationDenial::Reviewer(reason) => (
            Rejection::PermissionDeniedByUser,
            format!("auto-review denied permission: {reason}"),
        ),
        SessionAuthorizationDenial::ReturnedToRequester(reason) => (
            Rejection::ReturnedToRequester,
            auto_review_return_message(&reason),
        ),
    };
    ToolExecutionRecord::new(
        call,
        Some(args),
        class,
        ToolExecutionStatus::Rejected,
        Some(rejection),
        ToolResult::err(&call.name, message),
    )
}

/// The output handed to the requester when an auto-reviewer's `ask_user` returns
/// the call instead of deciding it.
fn auto_review_return_message(reason: &str) -> String {
    format!(
        "auto-review returned this call to you instead of deciding it: {reason}\n\
         Explain how it serves the current goal, or change the call; an ask that survives this round goes to the user."
    )
}

fn non_shell_tool_timeout_secs(tool_timeout_secs: Option<u64>, tool_name: &str) -> Option<u64> {
    (tool_name != names::TOOL_SHELL_EXEC
        && tool_name != names::TOOL_SHELL_WAIT
        && tool_name != names::TOOL_QUESTION
        && !is_subagent_tool_name(tool_name)
        && !is_subagent_control_tool_name(tool_name))
    .then_some(tool_timeout_secs)
    .flatten()
}

fn timed_out_tool_result(tool_name: &str, timeout_secs: u64) -> ToolResult {
    ToolResult::err_with_data(
        tool_name,
        format!("tool timed out after {timeout_secs}s"),
        serde_json::json!({
            "status": "timed_out",
            "timeout_secs": timeout_secs,
        }),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolCallRecordOutcome {
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Deserialize)]
struct WorkflowTodosPayload {
    items: Vec<TodoItem>,
}

impl Agent {
    async fn prepare_tool_history_output(
        &self,
        record: &mut ToolExecutionRecord,
        masking: &mut Option<JoinHandle<Result<ToolResult>>>,
    ) -> Result<ToolResult> {
        if let Some(output) = &record.history_output {
            return Ok(output.clone());
        }
        if masking.is_none() {
            *masking = self.mask_tool_result_at_creation(&record.output);
        }
        let output = match masking {
            Some(job) => job
                .await
                .map_err(|error| anyhow!("masking task failed: {error}"))??,
            None => record.output.clone(),
        };
        record.history_output = Some(output.clone());
        Ok(output)
    }

    #[cfg(test)]
    pub(super) async fn execute_tool_call<E, A, Efut, Afut>(
        &mut self,
        call: &HistoryToolCall,
        on_event: &mut E,
        approve: &mut A,
    ) -> Result<ToolExecutionRecord>
    where
        E: FnMut(AgentEvent) -> Efut,
        A: FnMut(PermissionRequest) -> Afut,
        Efut: Future<Output = Result<()>>,
        Afut: Future<Output = Result<PermissionApproval>>,
    {
        let prepared = prepare(self, call).await?;

        execute_tool_call(self, call, prepared, on_event, approve)
            .await?
            .finish(self, on_event)
            .await?
            .ok_or_else(|| anyhow!("tool call cancelled"))
    }

    #[cfg(test)]
    pub(crate) async fn execute_subagent_control_tool_for_test(
        &self,
        tool_name: &str,
        args: &Value,
    ) -> ToolResult {
        execute_control_for_test(self, tool_name, args)
            .await
            .unwrap()
    }

    #[cfg(test)]
    pub(super) fn append_assistant_tool_calls(
        &mut self,
        turn_text: &str,
        tool_calls: &[HistoryToolCall],
    ) -> Result<()> {
        self.append_assistant_tool_calls_with_reasoning_content(turn_text, None, None, tool_calls)
    }

    #[cfg(test)]
    fn append_assistant_tool_calls_with_reasoning_content(
        &mut self,
        turn_text: &str,
        reasoning_content: Option<&str>,
        replay: Option<&str>,
        tool_calls: &[HistoryToolCall],
    ) -> Result<()> {
        let mut parts = Vec::new();
        if !turn_text.is_empty() {
            parts.push(crate::projection::protocol_frames::AssistantPart::Text {
                text: turn_text.to_string(),
            });
        }
        let replay = replay.and_then(
            crate::projection::protocol_frames::OpaqueReplayState::from_anthropic_thinking_blocks_json,
        );
        if reasoning_content.is_some() || replay.is_some() {
            parts.push(
                crate::projection::protocol_frames::AssistantPart::Reasoning {
                    item_id: None,
                    text: reasoning_content.unwrap_or_default().to_string(),
                    replay,
                    progress_update: false,
                },
            );
        }
        parts.extend(
            tool_calls
                .iter()
                .cloned()
                .map(crate::projection::protocol_frames::AssistantPart::ToolCall),
        );
        self.append_history_item(HistoryItem::AssistantTurn { parts })
            .map_err(|error| {
                anyhow!("assistant tool calls should remain protocol-compatible: {error}")
            })
    }

    pub(super) async fn execute_tool_call_and_record<E, A, Efut, Afut>(
        &mut self,

        pending: &mut Vec<PendingToolCall>,
        prepared: Option<ToolPreparation>,
        call: &HistoryToolCall,
        on_event: &mut E,
        approve: &mut A,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        A: FnMut(PermissionRequest) -> Afut,
        Efut: Future<Output = Result<()>>,
        Afut: Future<Output = Result<PermissionApproval>>,
    {
        let prepared = match prepared {
            Some(prepared) => prepared,
            None => prepare(self, call).await?,
        };

        let completed = execute_tool_call(self, call, prepared, on_event, approve).await?;
        match commit_completed(self, pending, completed, on_event).await? {
            ToolCallRecordOutcome::Completed => Ok(()),
            ToolCallRecordOutcome::Cancelled => Err(anyhow!("{} cancelled", call.name)),
        }
    }

    /// Executes model-issued calls in order. Contiguous ordinary tools that
    /// explicitly support parallel execution are polled together after a
    /// no-prompt permission preflight; results are returned in model order.
    /// Subagents retain separate batching rules when model parallel calls are enabled.
    pub(super) async fn execute_tool_calls_and_record<E, A, Efut, Afut>(
        &mut self,
        pending: &mut Vec<PendingToolCall>,
        mut deferred: Option<ToolPreparation>,
        calls: &[HistoryToolCall],
        on_event: &mut E,
        approve: &mut A,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        A: FnMut(PermissionRequest) -> Afut,
        Efut: Future<Output = Result<()>>,
        Afut: Future<Output = Result<PermissionApproval>>,
    {
        let mut index = 0;
        while index < calls.len() {
            if !is_subagent_tool_name(&calls[index].name) {
                let mut group = Vec::new();
                if deferred.is_none() && self.active_model_metadata().parallel_tool_calls {
                    for call in &calls[index..] {
                        let Some(prepared) =
                            prepare_parallel_tool_call(self, call, &mut deferred).await?
                        else {
                            break;
                        };
                        group.push(prepared);
                    }
                }
                if group.len() > 1 {
                    let end = index + group.len();
                    let start = pending.len();
                    execute_parallel_tool_call_batch(self, group, pending, on_event).await?;
                    for (offset, call) in calls[index..end].iter().enumerate() {
                        let result = pending[start].commit(self, on_event).await;
                        pending.remove(start);
                        let error = match result {
                            Ok(ToolCallRecordOutcome::Completed) => continue,
                            Ok(ToolCallRecordOutcome::Cancelled) => {
                                anyhow!("{} cancelled", call.name)
                            }
                            Err(error) => error,
                        };
                        pending.truncate(start);
                        cancel_parallel_calls_best_effort(
                            calls[index + offset + 1..end]
                                .iter()
                                .map(|call| (call.call_id.clone(), call.name.clone()))
                                .collect(),
                            on_event,
                        )
                        .await;
                        return Err(error);
                    }
                    index = end;
                    continue;
                }
                let first = group
                    .pop()
                    .map(|item| ToolPreparation::Ready(item.operation))
                    .or_else(|| deferred.take());
                self.execute_tool_call_and_record(pending, first, &calls[index], on_event, approve)
                    .await?;
                index += 1;
                continue;
            }

            let mut end = index + 1;
            if self.active_model_metadata().parallel_tool_calls {
                while calls
                    .get(end)
                    .is_some_and(|call| is_subagent_tool_name(&call.name))
                {
                    end += 1;
                }
            }
            execute_subagent_tool_call_batch(self, &calls[index..end], pending, on_event, approve)
                .await?;
            index = end;
        }
        Ok(())
    }

    pub(super) async fn record_tool_call_result<E, Efut>(
        &mut self,
        call: &HistoryToolCall,
        mut record: ToolExecutionRecord,
        on_event: &mut E,
    ) -> Result<ToolCallRecordOutcome>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        debug!(
            tool_name = %call.name,
            call_id = %call.call_id,
            output = ?record.output,
            effects = ?record.effects,
            "tool call completed"
        );

        let output = self
            .prepare_tool_history_output(&mut record, &mut None)
            .await?;
        let output_json = serde_json::to_string(&output.for_text_history())?;
        self.append_prepared_history_item(HistoryItem::ToolOutput {
            call_id: call.call_id.clone(),
            output_json,
            attachments: output.attachments,
        })?;
        if let Some(usage) = self.projected_token_usage() {
            on_event(AgentEvent::TokenUsageUpdated {
                used_tokens: usage.used_tokens,
                context_window_tokens: usage.context_window_tokens,
                input_tokens: usage.input_tokens,
                // This is a projection refresh, not a new provider response.
                // The TUI already accumulates the response's output tokens.
                output_tokens: 0,
                output_duration_ms: None,
                cached_tokens: usage.cached_tokens,
                cache_report: None,
            })
            .await?;
        }

        debug!(
            history_len = self.active_history_items().len(),
            "tool output appended to history"
        );

        if is_cancelled_subagent_record(&record) {
            return Ok(ToolCallRecordOutcome::Cancelled);
        }

        Ok(ToolCallRecordOutcome::Completed)
    }
}

#[cfg(test)]
#[path = "../../tests/internal/agent/tool_execution/tool_execution_tests.rs"]
mod tests;
