use tokio::sync::mpsc;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{Result, anyhow, bail};
#[cfg(test)]
use serde_json::json;
use tokio::task::JoinHandle;

use crate::agent::{Agent, ConfiguredPrimaryRouteFactory};
use crate::configuration::{
    AppConfig, ConfigSnapshot, ConfigSubscription, ModelRoute, ProviderConfig, SubmitWhileRunning,
};
use crate::session::runner::{ModelCatalogEntry, ModelCatalogReasoning, ModelCatalogUpdatedEvent};
use crate::session::subagent::SubagentPool;
use crate::session::{
    ErrorEvent, ErrorId, NoticeEvent, NoticeId, NoticeKind, SessionCommand, SessionTransportEvent,
    TurnOutcome,
};

use super::handle::Lease;
pub use super::handle::SessionEngineIngress;
use super::restore::initial_session_metadata;
#[cfg(test)]
use super::restore::rehydrate_agent_from_transcript;
use super::subscription::{Publication, SessionTransportEventSender, SessionView};
use super::tasks::delivery::BackgroundCompletion;

mod compaction;
mod config_reload;
mod control;
mod mcp;
mod runtime;

use crate::event_store::remove_empty_session_file;
#[cfg(test)]
use crate::session::AgentRunner;
use crate::session::{TokenUsageEvent, TranscriptRecorder};
pub(crate) use config_reload::*;
pub(crate) use control::*;

/// Frontend-owned event stream emitted by the session engine.
pub(crate) struct SessionEngineEventEgress {
    event_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
}

impl SessionEngineEventEgress {
    pub(crate) fn into_receiver(self) -> mpsc::UnboundedReceiver<SessionTransportEvent> {
        self.event_rx
    }
}

/// Session-owned boundary between frontend intent and backend execution.
///
/// A started engine owns the agent, transcript, MCP discovery, and execution
/// loop. The frontend receives only its command ingress and event egress.
pub struct SessionEngine {
    #[cfg(test)]
    control_rx: Option<mpsc::UnboundedReceiver<SessionEngineControl>>,
    #[cfg(test)]
    event_tx: Option<mpsc::UnboundedSender<SessionTransportEvent>>,
    ingress: Option<SessionEngineIngress>,
    event_rx: Option<mpsc::UnboundedReceiver<SessionTransportEvent>>,
    engine_task: Option<JoinHandle<Result<()>>>,
    config_subscription: Option<ConfigSubscription>,
    transcript: Option<(Arc<StdMutex<TranscriptRecorder>>, super::list::Directory)>,
}

/// Backend-only startup settings for an interactive session engine.
#[derive(Debug, Clone)]
pub struct SessionEngineConfig {
    pub(crate) manager: super::SessionManager,
    pub(crate) follow_selection: bool,
    pub sessions_dir: PathBuf,
    pub startup_notices: Vec<NoticeEvent>,
    pub submit_while_running: SubmitWhileRunning,
    /// Routes keyed by their provider-qualified display name (`provider/model`).
    pub model_routes: indexmap::IndexMap<String, ModelRoute>,
    /// Whether each route has a non-empty credential configured.
    pub route_api_key_configured: indexmap::IndexMap<String, bool>,
    /// Global default route used only when starting a new session.
    pub new_session_default_route: ModelRoute,
    pub new_session_permission_mode: crate::configuration::PermissionMode,
    pub new_session_subagents_policy: crate::configuration::SubagentsConfig,
    /// Resolved expert default routes derived from the configuration.
    pub expert_default_routes: indexmap::IndexMap<String, ModelRoute>,
    /// Provider-qualified routes allowed for per-invocation expert selection and takeover.
    pub expert_allowed_models: indexmap::IndexMap<String, Vec<ModelRoute>>,
    pub expert_follow_main: std::collections::HashSet<String>,
    /// Reasoning level each expert declares in `[agents.<expert>]`.
    pub expert_reasoning_efforts:
        indexmap::IndexMap<String, crate::agent::request_builder::ModelReasoningEffort>,
    /// Provider catalog used to reconstruct expert route factories after configuration updates.
    pub providers: indexmap::IndexMap<String, crate::configuration::ProviderConfig>,
    pub global_retry: crate::configuration::RetryConfig,
    /// Provider-specific API-key remediation keyed by provider name.
    pub provider_api_key_hints: indexmap::IndexMap<String, String>,
    /// Fallback remediation if a provider-specific hint is unavailable.
    pub api_key_hint: String,
    pub mcp_config_path: PathBuf,
    pub mcp_config: indexmap::IndexMap<String, crate::configuration::McpServerConfig>,
    pub runtime_catalog: crate::model::ResolvedRuntimeCatalog,
}

/// Initial presentation data projected while the engine takes ownership.
#[derive(Debug, Clone, Default)]
pub struct SessionEngineProjection {
    pub session_id: String,
    pub session_title: Option<String>,
    pub model_id: String,
    pub model_label: String,
    pub permission_mode_label: String,
    pub redact_enabled: bool,
    pub fast_mode_tier: Option<crate::model::service_tier::FastModeTier>,
    pub api_key_configured: bool,
    pub fake_client: Option<crate::model::fake::FakeClient>,
}

impl SessionEngineConfig {
    pub(super) fn model_label(&self, agent: &Agent) -> String {
        agent
            .primary_route()
            .and_then(|route| {
                self.providers
                    .get(&route.provider)
                    .map(|provider| provider.model_label(&route.model))
            })
            .unwrap_or_else(|| agent.route_display_name())
    }
}

impl SessionEngine {
    #[cfg(test)]
    pub(crate) fn new() -> (Self, SessionEngineIngress, SessionEngineEventEgress) {
        let (mut engine, ingress, _) = Self::new_published("test");
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        engine.event_tx = Some(event_tx);
        (engine, ingress, SessionEngineEventEgress { event_rx })
    }

    #[cfg(test)]
    pub(crate) fn new_published(
        session_id: &str,
    ) -> (Self, SessionEngineIngress, SessionTransportEventSender) {
        Self::new_published_in(
            Default::default(),
            SessionEngineProjection {
                session_id: session_id.to_owned(),
                ..Default::default()
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn new_published_in(
        manager: super::SessionManager,
        projection: SessionEngineProjection,
    ) -> (Self, SessionEngineIngress, SessionTransportEventSender) {
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let session_id = projection.session_id.clone();
        let publication = Publication::new(SessionView::new(projection));
        let event_tx = SessionTransportEventSender::Live(publication.clone());
        let ingress = SessionEngineIngress::new(
            session_id,
            manager,
            event_tx.clone(),
            publication,
            control_tx,
            SubagentPool::new(),
            std::sync::Weak::new(),
        );
        (
            Self {
                control_rx: Some(control_rx),
                event_tx: None,
                ingress: None,
                event_rx: None,
                engine_task: None,
                config_subscription: None,
                transcript: None,
            },
            ingress,
            event_tx,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_managed(
        manager: super::SessionManager,
        projection: SessionEngineProjection,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<SessionEngineControl>,
        SessionTransportEventSender,
    ) {
        let (mut engine, ingress, event_tx) = Self::new_published_in(manager, projection);
        let control_rx = engine.control_rx.take().unwrap();
        engine.event_rx = Some(ingress.handle().subscribe().unwrap().events);
        engine.ingress = Some(ingress);
        (engine, control_rx, event_tx)
    }

    #[cfg(test)]
    pub(crate) fn start(
        mut agent: Agent,
        transcript: Arc<StdMutex<TranscriptRecorder>>,
        model_label: String,
        config: SessionEngineConfig,
        snapshot: &ConfigSnapshot,
    ) -> Result<(Self, SessionEngineProjection)> {
        rehydrate_agent_from_transcript(&mut agent, &transcript)?;
        Self::start_prepared(agent, transcript, model_label, config, snapshot, None)
            .map(|(engine, view)| (engine, view.projection))
    }

    pub(super) fn start_prepared(
        mut agent: Agent,
        transcript: Arc<StdMutex<TranscriptRecorder>>,
        model_label: String,
        mut config: SessionEngineConfig,
        snapshot: &ConfigSnapshot,
        token_usage: Option<TokenUsageEvent>,
    ) -> Result<(Self, SessionView)> {
        if !config.manager.is_temporary() {
            agent.set_redaction_enabled(snapshot.config.global.redact);
        }
        let (session_id, session_title) = initial_session_metadata(&transcript)?;
        let mut view = SessionView::installed(
            &agent,
            session_id.clone(),
            session_title,
            agent.runtime_context()?,
            model_label,
            route_has_api_key(
                &config.route_api_key_configured,
                &agent.route_display_name(),
            ),
        );
        view.token_usage = token_usage;
        view.models = model_catalog_updated_event(&snapshot.config).models;
        view.expert_models = config
            .expert_default_routes
            .iter()
            .map(|(name, route)| (name.clone(), route.display_name()))
            .collect();
        view.expert_follow_main
            .clone_from(&config.expert_follow_main);
        view.expert_allowed_models = config
            .expert_allowed_models
            .iter()
            .map(|(name, routes)| {
                (
                    name.clone(),
                    routes.iter().map(ModelRoute::display_name).collect(),
                )
            })
            .collect();
        view.restore_history(
            transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?
                .records(),
        );
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let directory = config.manager.directory.clone();
        let publication = Publication::new(view);
        let event_tx = SessionTransportEventSender::Live(publication.clone());
        let ingress = SessionEngineIngress::new(
            session_id,
            config.manager.clone(),
            event_tx.clone(),
            publication.clone(),
            control_tx.clone(),
            SubagentPool::new(),
            Arc::downgrade(&transcript),
        );
        let subagent_runtime = ingress.handle().0.subagents.clone();
        let lease = Lease(ingress.clone());
        ingress.handle().bind_writer(
            &mut *transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?,
        );
        let initial = if config.follow_selection {
            publication.subscribe(true)
        } else {
            ingress.handle().subscribe()?
        };
        let event_rx = initial.events;
        report_notices(&event_tx, std::mem::take(&mut config.startup_notices));
        let updates = ingress.clone();
        let config_subscription = snapshot.subscribe(move |update| {
            let _ = updates.send_internal(SessionEngineCommand::ConfigUpdate(update));
        });
        let child_live_text = crate::session::child_view::ChildLiveText::default();
        let (child_event_tx, child_event_rx) = SessionTransportEventSender::channel();
        spawn_child_event_forwarder(child_event_rx, event_tx.clone());
        // The Jev backend records its reviews in a `reviewer` child session through
        // the same pool the expert backend uses. It is resolved here, where the
        // reviewer route is known and a client failure still reaches the caller
        // that reports it.
        let jev_reviewer = reviewer_jev_config(&agent, &config.providers)
            .map(|jev| {
                crate::session::permission::review::jev::JevReviewer::new(
                    jev,
                    Arc::clone(&transcript),
                    Some(crate::session::runner::subagent_event_sender(
                        child_event_tx.clone(),
                    )),
                    subagent_runtime.clone(),
                    config.sessions_dir.clone(),
                )
                .map(|reviewer| {
                    std::sync::Arc::new(reviewer)
                        as std::sync::Arc<dyn crate::session::permission::AutoReviewService>
                })
            })
            .transpose()?;
        let task = tokio::spawn(runtime::run(
            agent,
            Arc::clone(&transcript),
            config,
            lease,
            jev_reviewer,
            control_rx,
            control_tx.clone(),
            event_tx.clone(),
            subagent_runtime,
            child_live_text,
            child_event_tx,
        ));
        Ok((
            Self {
                #[cfg(test)]
                control_rx: None,
                #[cfg(test)]
                event_tx: None,
                ingress: Some(ingress),
                event_rx: Some(event_rx),
                engine_task: Some(task),
                config_subscription: Some(config_subscription),
                transcript: Some((transcript, directory)),
            },
            initial.view,
        ))
    }

    /// Transfer the frontend command ingress to the TUI.
    pub fn take_ingress(&mut self) -> SessionEngineIngress {
        self.ingress
            .take()
            .expect("session engine command ingress already taken")
    }

    pub(crate) fn take_event_egress(&mut self) -> SessionEngineEventEgress {
        SessionEngineEventEgress {
            event_rx: self
                .event_rx
                .take()
                .expect("session engine event egress already taken"),
        }
    }

    pub async fn join(mut self) -> Result<()> {
        let mut failure = None;
        self.config_subscription.take();

        if let Some(task) = self.engine_task.take() {
            failure = match task.await {
                Ok(result) => result.err(),
                Err(error) => Some(anyhow!("session engine task failed: {error}")),
            };
        }
        if let Some((transcript, directory)) = self.transcript.take() {
            let cleanup = (|| -> Result<()> {
                let recorder = transcript
                    .lock()
                    .map_err(|_| anyhow!("transcript recorder poisoned"))?;
                if let Some(failure) = recorder.io_failure() {
                    return Err(anyhow!("{failure}"));
                }
                if !recorder.is_in_memory() && remove_empty_session_file(recorder.path())? {
                    directory.refresh();
                }
                Ok(())
            })();
            if let Err(error) = cleanup
                && failure.is_none()
            {
                failure = Some(error);
            }
        }

        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    #[cfg(test)]
    pub(crate) async fn recv_control(&mut self) -> Option<SessionEngineControl> {
        self.control_rx
            .as_mut()
            .expect("test engine control receiver unavailable")
            .recv()
            .await
    }

    #[cfg(test)]
    pub(crate) fn try_recv_control(
        &mut self,
    ) -> Result<SessionEngineControl, mpsc::error::TryRecvError> {
        self.control_rx
            .as_mut()
            .expect("test engine control receiver unavailable")
            .try_recv()
    }

    /// Transfer internal control and event endpoints to the session executor.
    #[cfg(test)]
    pub(crate) fn into_session_executor_parts(
        self,
        control_tx: mpsc::UnboundedSender<SessionEngineControl>,
    ) -> (
        mpsc::UnboundedReceiver<SessionEngineControl>,
        mpsc::UnboundedSender<SessionEngineControl>,
        mpsc::UnboundedSender<SessionTransportEvent>,
    ) {
        (
            self.control_rx
                .expect("test engine control receiver unavailable"),
            control_tx,
            self.event_tx.expect("test engine event sender unavailable"),
        )
    }
}

fn missing_api_key_error(api_key_hint: &str) -> ErrorEvent {
    ErrorEvent::new(format!(
        "API key is not set for the selected provider. {}",
        api_key_hint
    ))
    .with_message_id(ErrorId::MissingApiKey)
    .with_args([("hint", api_key_hint)])
}

fn send_missing_api_key_error(
    session_transport_tx: &SessionTransportEventSender,
    route_display_name: &str,
    provider_api_key_hints: &indexmap::IndexMap<String, String>,
    api_key_hint: &str,
) {
    let hint = route_api_key_hint(route_display_name, provider_api_key_hints, api_key_hint);
    let _ = session_transport_tx.send(SessionTransportEvent::Error(missing_api_key_error(&hint)));
    let _ = session_transport_tx.send(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Aborted,
    });
}

fn report_load_errors(tx: &SessionTransportEventSender, errors: Vec<String>) {
    report_notices(
        tx,
        errors
            .into_iter()
            .map(|message| NoticeEvent::new(message, NoticeKind::RecoverableError)),
    );
}

fn report_notices(
    tx: &SessionTransportEventSender,
    notices: impl IntoIterator<Item = NoticeEvent>,
) {
    for notice in notices {
        let _ = tx.send(SessionTransportEvent::Notice(notice));
    }
}

fn spawn_child_event_forwarder(
    mut child_event_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
    session_transport_tx: SessionTransportEventSender,
) {
    tokio::spawn(async move {
        while let Some(event) = child_event_rx.recv().await {
            if session_transport_tx.send(event).is_err() {
                break;
            }
        }
    });
}

/// Typesafe Jev settings when the route the reviewer resolves to names a
/// provider that declares `reviewer = "jev"`.
fn reviewer_jev_config(
    agent: &Agent,
    providers: &indexmap::IndexMap<String, ProviderConfig>,
) -> Option<crate::configuration::JevReviewConfig> {
    // A route that cannot be resolved here is left to the chat backend, which
    // reports its own resolution failure as the denial reason.
    let route = crate::agent::AgentFactory::resolve_subagent_route(
        agent,
        &crate::agent::AgentTemplate::reviewer(),
        None,
        false,
    )
    .ok()?;
    crate::configuration::jev_review_for_route(providers, &route)
}

#[cfg(test)]
#[path = "../../tests/internal/session/engine/engine_tests.rs"]
mod tests;
