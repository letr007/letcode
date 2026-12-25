use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, bail};
use futures_util::future::BoxFuture;
use serde_json::json;

use crate::agent::{
    Agent, SubagentDelegate, SubagentInvocation, subagent_tool_name_for_agent_name,
};
use crate::session::TranscriptRecorder;
use crate::session::child_view::ChildLiveText;
use crate::session::engine::{SessionEngineCommand, SessionEngineControl};
use crate::subagent::{SubagentControl, SubagentFailureKind, SubagentPool, SubagentStatus};
use crate::tool::{ToolResult, ToolSubagentCall, ToolSubagentControl};

use super::events::{SessionTransportEvent, SessionTransportEventSender};
use super::formatting::compact_subagent_summary;
use super::subagent_event_sender;

pub(crate) fn launch_subagent_call(
    parent: &Agent,
    delegate: &dyn SubagentDelegate,
    call: ToolSubagentCall,
) -> BoxFuture<'static, Result<ToolResult>> {
    match call {
        ToolSubagentCall::Launch {
            agent_name,
            invocation,
        } => delegate.run_named(parent, agent_name, invocation),
        ToolSubagentCall::Control(command) => delegate.control(command),
        ToolSubagentCall::Send {
            session_id,
            message,
        } => Box::pin(std::future::ready(delegate.send(
            parent,
            &session_id,
            &message,
        ))),
    }
}

#[derive(Clone)]
pub(super) struct RunnerSubagentDelegate {
    pub(super) interactions: crate::session::interaction::Interactions,
    pub(super) member_delivery: bool,
    pub(super) runtime: SubagentPool,
    pub(super) sessions_dir: PathBuf,
    pub(super) transcript: Arc<Mutex<TranscriptRecorder>>,
    pub(super) event_tx: Option<SessionTransportEventSender>,
    pub(super) background_event_tx: Option<SessionTransportEventSender>,
    pub(super) completion_events: Option<Arc<Mutex<SessionTransportEventSender>>>,
    pub(super) child_live_text: Option<ChildLiveText>,
    #[cfg(test)]
    pub(super) background_child_started_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    pub(super) route_api_key_configured: indexmap::IndexMap<String, bool>,
    pub(super) provider_api_key_hints: indexmap::IndexMap<String, String>,
    pub(super) api_key_hint: String,
    pub(super) background_control_tx:
        Option<tokio::sync::mpsc::UnboundedSender<SessionEngineControl>>,
}

impl RunnerSubagentDelegate {
    fn hard_failure_result(
        tool_name: &str,
        agent_name: &str,
        child_session_id: Option<String>,
        summary: String,
    ) -> ToolResult {
        let error_message = summary.clone();
        let data = json!({
            "agent_name": agent_name,
            "child_session_id": child_session_id,
            "status": SubagentStatus::Failed.as_str(),
            "failure_kind": SubagentFailureKind::Hard.as_str(),
            "summary": compact_subagent_summary(&summary),
            "full_summary": summary,
            "active": false,
        });
        ToolResult::err_with_data(tool_name, error_message, data)
    }

    fn capacity_result(
        tool_name: &str,
        agent_name: Option<&str>,
        session_id: Option<String>,
        error: &crate::subagent::SubagentCapacityExceeded,
    ) -> ToolResult {
        ToolResult::err_with_data(
            tool_name,
            error.to_string(),
            json!({
                "agent_name": agent_name,
                "session_id": session_id,
                "status": "not_started",
                "started": false,
                "active": false,
                "accepted": false,
                "reason": "concurrency_limit",
                "max_concurrent": error.limit,
                "summary": error.to_string(),
            }),
        )
    }

    fn route_display_name(
        &self,
        parent: &Agent,
        agent_name: &str,
        invocation: &SubagentInvocation,
    ) -> Result<String> {
        let template = crate::agent::AgentTemplate::from_name(agent_name)
            .ok_or_else(|| anyhow!("unknown subagent template: {agent_name}"))?;
        if let Some(route) = &invocation.model {
            return crate::agent::AgentFactory::resolve_subagent_route(
                parent,
                &template,
                Some(route),
                false,
            )
            .map(|route| route.display_name());
        }
        let Some(target_child_session_id) = invocation.input.target_child_session_id.as_deref()
        else {
            return crate::agent::AgentFactory::resolve_subagent_route(
                parent, &template, None, false,
            )
            .map(|route| route.display_name());
        };
        let parent_records = self
            .transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))
            .and_then(|recorder| crate::event_store::read_records(recorder.path()))?;
        let child = SubagentPool::child_sessions(&self.sessions_dir, &parent_records)
            .into_iter()
            .find(|child| child.child_session_id == target_child_session_id)
            .ok_or_else(|| {
                anyhow!(
                    "takeover failed: child_session_id `{target_child_session_id}` is not a known child of this parent"
                )
            })?;
        if child.agent_name != agent_name {
            bail!(
                "takeover failed: child `{target_child_session_id}` is agent `{}`, expected `{agent_name}`",
                child.agent_name
            );
        }
        let child_records = crate::event_store::read_records_allow_partial_tail(
            crate::event_store::child_sessions_dir(&self.sessions_dir)
                .join(format!("{target_child_session_id}.jsonl")),
        )?;
        let recorded_route =
            crate::projection::restore_latest_model(&child_records).ok_or_else(|| {
                anyhow!(
                    "takeover failed: child `{target_child_session_id}` has no recorded model route"
                )
            })?;
        let recorded_route = crate::configuration::ModelRoute::parse(&recorded_route)?;
        crate::agent::AgentFactory::resolve_subagent_route(
            parent,
            &template,
            Some(&recorded_route),
            true,
        )
        .map(|route| route.display_name())
    }

    fn missing_api_key_result(
        &self,
        tool_name: &str,
        agent_name: &str,
        route_display_name: String,
    ) -> ToolResult {
        let provider = route_display_name
            .split_once('/')
            .map(|(provider, _)| provider)
            .unwrap_or("selected");
        let hint = self
            .provider_api_key_hints
            .get(provider)
            .cloned()
            .unwrap_or_else(|| self.api_key_hint.clone());
        let summary = format!("API key is not set for the selected provider. {hint}");
        let data = json!({
            "agent_name": agent_name,
            "route": route_display_name,
            "status": SubagentStatus::Failed.as_str(),
            "failure_kind": SubagentFailureKind::Hard.as_str(),
            "summary": summary,
            "full_summary": summary,
            "active": false,
        });
        ToolResult::err_with_data(tool_name, summary, data)
    }

    fn parent_records(&self) -> Result<Vec<crate::event_store::TranscriptRecord>> {
        self.transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))
            .and_then(|recorder| {
                crate::event_store::read_records_allow_partial_tail(recorder.path())
            })
    }

    fn subagent_control(&self) -> SubagentControl {
        SubagentControl::new(
            self.runtime.clone(),
            self.sessions_dir.clone(),
            self.transcript.clone(),
        )
    }
    pub(super) fn install_swarm(&self, agent: &Agent, prepared: crate::subagent::PreparedSwarm) {
        let control_tx = self
            .background_control_tx
            .clone()
            .expect("root control channel");
        self.runtime.install_swarm(prepared, |generation| {
            self.message_host(agent, control_tx, generation)
        });
    }

    fn message_host(
        &self,
        agent: &Agent,
        control_tx: tokio::sync::mpsc::UnboundedSender<SessionEngineControl>,
        generation: u64,
    ) -> crate::subagent::MessageHost {
        let event_tx = self
            .background_event_tx
            .clone()
            .or_else(|| self.event_tx.clone());
        let event_sender = event_tx.map(|tx| {
            subagent_event_sender((tx, self.child_live_text.clone(), self.interactions.clone()))
        });
        let sessions_dir = self.sessions_dir.clone();
        let route_keys = self.route_api_key_configured.clone();
        let hints = self.provider_api_key_hints.clone();
        let hint = self.api_key_hint.clone();
        let event_tx = self.event_tx.clone();
        let background_event_tx = self.background_event_tx.clone();
        let live_text = self.child_live_text.clone();
        let interactions = self.interactions.clone();
        let make_delegate: crate::subagent::MessageDelegateFactory =
            Arc::new(move |runtime, transcript| {
                Ok(Arc::new(RunnerSubagentDelegate {
                    interactions: interactions.clone(),
                    member_delivery: true,
                    runtime,
                    sessions_dir: sessions_dir.clone(),
                    transcript,
                    event_tx: event_tx.clone(),
                    background_event_tx: background_event_tx.clone(),
                    completion_events: None,
                    child_live_text: live_text.clone(),
                    #[cfg(test)]
                    background_child_started_tx: None,
                    route_api_key_configured: route_keys.clone(),
                    provider_api_key_hints: hints.clone(),
                    api_key_hint: hint.clone(),
                    background_control_tx: None,
                }))
            });
        crate::subagent::MessageHost {
            seed: Mutex::new(crate::agent::AgentFactory::launch_seed(agent)),
            current_permission_mode: agent.permission_mode_reader(),
            sessions_dir: self.sessions_dir.clone(),
            root_transcript: self.transcript.clone(),
            delegate: make_delegate,
            event_sender,
            wake_root: Arc::new(move |root_session_id| {
                control_tx
                    .send(SessionEngineControl::Command(
                        SessionEngineCommand::SwarmMessageReady {
                            root_session_id,
                            generation,
                        },
                    ))
                    .map_err(|_| anyhow!("root execution channel closed"))
            }),
        }
    }
}

impl SubagentDelegate for RunnerSubagentDelegate {
    fn prepare(&self, agent: &Agent) -> Result<()> {
        if agent.subagents_policy().mode != crate::configuration::SubagentMode::Swarm {
            return Ok(());
        }
        let records = self.parent_records()?;
        if crate::subagent::swarm::caller_identity(&records)?.is_some() {
            return Ok(());
        }
        let Some(control_tx) = self.background_control_tx.clone() else {
            return Ok(());
        };
        let generation = self.runtime.swarm_snapshot(&self.sessions_dir, &records)?;
        let generation = self
            .runtime
            .swarm_generation(&generation.root.session_id)
            .expect("restored authority");
        self.runtime
            .install_message_host(&records, self.message_host(agent, control_tx, generation))
    }

    fn has_user_message(&self) -> Result<bool> {
        let records = self.parent_records()?;
        let Some(first) = records.first() else {
            return Ok(false);
        };
        if crate::projection::restore_subagents_policy(&records)?.mode
            != crate::configuration::SubagentMode::Swarm
        {
            return Ok(false);
        }
        let identity = crate::subagent::swarm::caller_identity(&records)?;
        let root = identity
            .as_ref()
            .map_or(first.session_id.as_str(), |member| {
                member.root_session_id.as_str()
            });
        self.runtime.member_message_pending(root, &first.session_id)
    }

    fn take_user_message(&self) -> Result<Option<String>> {
        let records = self.parent_records()?;
        let Some(first) = records.first() else {
            return Ok(None);
        };
        if crate::projection::restore_subagents_policy(&records)?.mode
            != crate::configuration::SubagentMode::Swarm
        {
            return Ok(None);
        }
        let identity = crate::subagent::swarm::caller_identity(&records)?;
        let root = identity
            .as_ref()
            .map_or(first.session_id.as_str(), |member| {
                member.root_session_id.as_str()
            });
        self.runtime.take_member_message(root, &first.session_id)
    }

    fn send(&self, parent: &Agent, target: &str, message: &str) -> Result<ToolResult> {
        self.prepare(parent)?;
        let pending = match self.runtime.enqueue_member_message(
            &self.sessions_dir,
            &self.parent_records()?,
            target,
            message,
        ) {
            Ok(pending) => pending,
            Err(error) => {
                if let Some(capacity) =
                    error.downcast_ref::<crate::subagent::SubagentCapacityExceeded>()
                {
                    return Ok(Self::capacity_result(
                        crate::tool_names::TOOL_AGENT_SEND,
                        None,
                        Some(target.to_string()),
                        capacity,
                    ));
                }
                return Err(error);
            }
        };
        Ok(ToolResult::ok(
            crate::tool_names::TOOL_AGENT_SEND,
            json!({"session_id": target, "accepted":true,"queued":pending}),
        ))
    }

    fn for_child(
        &self,
        transcript: Arc<Mutex<TranscriptRecorder>>,
    ) -> Result<Arc<dyn SubagentDelegate>> {
        let mut delegate = self.clone();
        delegate.transcript = transcript;
        delegate.member_delivery = self.background_control_tx.is_some() || self.member_delivery;
        delegate.background_control_tx = None;
        delegate.completion_events = None;
        Ok(Arc::new(delegate))
    }

    fn take_member_result(&self) -> Result<Option<crate::subagent::SubagentRunSummary>> {
        if !self.member_delivery {
            return Ok(None);
        }
        let id = self
            .transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?
            .session_id()
            .to_owned();
        self.runtime.take_member_result(&id)
    }

    fn take_completed(
        &self,
        redactor: Option<Arc<crate::redact::Redactor>>,
    ) -> Result<Vec<crate::subagent::SubagentRunSummary>> {
        let mut completed = Vec::new();
        while let Some(result) = self.take_member_result()? {
            let text =
                crate::session::tasks::delivery::format_background_subagent_completion(&result);
            let mut transcript = self
                .transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            let text = match &redactor {
                Some(redactor) => {
                    crate::redact::mask_text(redactor, Some(transcript.session_id()), &text)?
                }
                None => text,
            };
            transcript.record_internal_continuation(
                text,
                crate::event_store::InternalContinuationSource::SubagentCompletion,
            )?;
            completed.push(result);
        }
        Ok(completed)
    }

    fn control(&self, command: ToolSubagentControl) -> BoxFuture<'static, Result<ToolResult>> {
        let control = self.subagent_control();
        Box::pin(async move { control.control(command).await })
    }

    fn run_named(
        &self,
        parent: &Agent,
        agent_name: &str,
        invocation: SubagentInvocation,
    ) -> BoxFuture<'static, Result<ToolResult>> {
        let ready = |result| -> BoxFuture<'static, Result<ToolResult>> {
            Box::pin(std::future::ready(Ok(result)))
        };
        let prepared = (|| -> Result<BoxFuture<'static, Result<ToolResult>>> {
            self.prepare(parent)?;
            let tool_name = subagent_tool_name_for_agent_name(agent_name)
                .expect("runner dispatched unknown subagent agent name");
            let route_display_name = match self.route_display_name(parent, agent_name, &invocation)
            {
                Ok(route) => route,
                Err(error) => {
                    return Ok(ready(Self::hard_failure_result(
                        tool_name,
                        agent_name,
                        invocation.input.target_child_session_id,
                        error.to_string(),
                    )));
                }
            };
            if !self
                .route_api_key_configured
                .get(&route_display_name)
                .copied()
                .unwrap_or(false)
            {
                return Ok(ready(self.missing_api_key_result(
                    tool_name,
                    agent_name,
                    route_display_name,
                )));
            }
            let target_child_session_id = invocation.input.target_child_session_id.clone();
            let (parent_session_id, launch_revision) = match self.transcript.lock() {
                Ok(recorder) => (recorder.session_id().to_string(), recorder.sequence()),
                Err(_) => {
                    let summary = "transcript recorder poisoned".to_string();
                    let data = json!({
                        "agent_name": agent_name,
                        "child_session_id": target_child_session_id,
                        "status": SubagentStatus::Failed.as_str(),
                        "failure_kind": SubagentFailureKind::Hard.as_str(),
                        "summary": summary,
                        "full_summary": summary,
                        "active": false,
                    });
                    return Ok(ready(ToolResult::err_with_data(tool_name, summary, data)));
                }
            };
            let parent_turn_id = format!(
                "turn-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
            );
            let background = invocation.input.background;
            if background && self.background_control_tx.is_none() && !self.member_delivery {
                return Ok(ready(ToolResult::err(
                    tool_name,
                    "background execution is unavailable in this runtime",
                )));
            }
            let parent_tool_call_id = invocation.parent_tool_call_id.clone();
            let started = self.runtime.start_named_governed(
                parent,
                agent_name,
                invocation,
                self.sessions_dir.clone(),
                parent_session_id.clone(),
                parent_turn_id,
                Some(self.transcript.clone()),
                if background {
                    self.background_event_tx.clone()
                } else {
                    self.event_tx.clone()
                }
                .map(|event_tx| {
                    subagent_event_sender((
                        event_tx,
                        self.child_live_text.clone(),
                        self.interactions.clone(),
                    ))
                }),
            );
            let mut started = match started {
                Ok(started) => started,
                Err(error) => {
                    if let Some(capacity) =
                        error.downcast_ref::<crate::subagent::SubagentCapacityExceeded>()
                    {
                        return Ok(ready(Self::capacity_result(
                            tool_name,
                            Some(agent_name),
                            target_child_session_id,
                            capacity,
                        )));
                    }
                    return Ok(ready(Self::hard_failure_result(
                        tool_name,
                        agent_name,
                        target_child_session_id,
                        error.to_string(),
                    )));
                }
            };

            let parent_events = started.parent_events();
            let ready_event = parent_events
                .as_ref()
                .or(self.event_tx.as_ref())
                .zip(parent_tool_call_id.as_ref())
                .map(|(tx, call_id)| {
                    (
                        tx.clone(),
                        SessionTransportEvent::SubagentRunReady {
                            parent_session_id: parent_session_id.clone(),
                            call_id: call_id.clone(),
                            run_id: started.run_id().to_string(),
                            child_session_id: started.receipt().child_session_id.clone(),
                            background,
                        },
                    )
                });
            let notify_ready = move || {
                if let Some((tx, event)) = ready_event {
                    let _ = tx.send(event);
                }
            };

            if background {
                #[cfg(test)]
                if let Some(started_tx) = &self.background_child_started_tx {
                    let _ = started_tx.send(started.receipt().child_session_id.clone());
                }
                let run_id = started.run_id().to_string();
                let receipt = started.receipt().clone();
                let runtime = self.runtime.clone();
                let generation = runtime.swarm_generation(&parent_session_id);
                let control_tx = self.background_control_tx.clone();
                let member_delivery = self.member_delivery;
                let task_events = if member_delivery {
                    parent_events
                } else {
                    self.background_event_tx
                        .clone()
                        .or_else(|| self.event_tx.clone())
                };
                if let Some(events) = task_events.clone() {
                    let owner = parent_session_id.clone();
                    let managed = runtime.manages_sessions();
                    let completion_events = self.completion_events.clone();
                    started.on_completion(move |summary| {
                        let sender = completion_events
                            .as_ref()
                            .map(|sender| sender.lock().expect("completion sender poisoned"));
                        crate::session::tasks::delivery::publish_background_completion(
                            sender.as_deref().unwrap_or(&events),
                            &owner,
                            parent_tool_call_id.clone(),
                            summary,
                            managed,
                        );
                    });
                }
                return Ok(Box::pin(async move {
                    notify_ready();
                    let abort_runtime = runtime.clone();
                    let abort = abort_runtime.spawn_background(async move {
                        let result = runtime
                            .complete_started_run(started)
                            .await
                            .map_err(|error| error.to_string());
                        if member_delivery {
                            if let Err(error) = result {
                                if let Some(tx) = task_events {
                                    let _ = tx.send(SessionTransportEvent::Error(
                                        crate::session::ErrorEvent::new(error),
                                    ));
                                } else {
                                    tracing::error!(%error, "member delegation failed");
                                }
                            }
                        } else if let Some(control_tx) = control_tx {
                            let _ = control_tx.send(SessionEngineControl::Command(
                                SessionEngineCommand::BackgroundSubagentCompleted {
                                    generation,
                                    launch_revision,
                                    parent_session_id,
                                    result,
                                },
                            ));
                        }
                    });
                    abort_runtime.attach_abort_handle(&run_id, abort);
                    Ok(ToolResult::ok(
                        tool_name,
                        json!({
                            "run_id": run_id,
                            "child_session_id": receipt.child_session_id,
                            "agent_name": receipt.agent_name,
                            "status": SubagentStatus::Running.as_str(),
                            "summary": receipt.summary,
                            "active": true,
                            "background": true,
                        }),
                    ))
                }));
            }

            notify_ready();
            let runtime = self.runtime.clone();
            let agent_name = agent_name.to_string();
            Ok(Box::pin(async move {
                let summary = runtime.complete_started_run(started).await;
                let summary = match summary {
                    Ok(summary) => summary,
                    Err(error) => {
                        return Ok(Self::hard_failure_result(
                            tool_name,
                            &agent_name,
                            target_child_session_id,
                            error.to_string(),
                        ));
                    }
                };

                let status = summary.status;
                let failure_kind = summary.failure_kind;
                let summary_text = summary.summary.clone();
                let compact_summary = compact_subagent_summary(&summary.summary);
                let model_text = summary.model_text();

                let data = json!({
                    "run_id": summary.run_id,
                    "child_session_id": summary.child_session_id,
                    "agent_name": summary.agent_name,
                    "status": status.as_str(),
                    "failure_kind": failure_kind.map(|kind| kind.as_str()),
                    "summary": compact_summary,
                    "full_summary": summary.summary,
                    "structured_result": summary.structured_result,
                    "active": false,
                });

                let result = if status == SubagentStatus::Completed {
                    ToolResult::ok(tool_name, data)
                } else {
                    ToolResult::err_with_data(tool_name, summary_text, data)
                };
                Ok(result.with_model_text(model_text))
            }))
        })();
        Box::pin(async move { prepared?.await })
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/subagent_delegate/tests.rs"]
mod tests;
