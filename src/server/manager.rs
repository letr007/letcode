use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Result;
use tokio::sync::{broadcast, watch};

use crate::request_builder::ModelReasoningEffort;
use crate::session::settings::{InvalidInitialSetting, SessionInitialSettings};
use crate::session::{SessionEngine, SessionEngineProjection};

use super::bridge::{ServerBridge, ServerInitialState};
use super::protocol::{
    ApiError, ModelOptionView, PermissionDecisionKind, SessionActivatedResponse, SessionRunStatus,
    SessionStatusChange, SessionSummaryView, SkillCardView, TodoItemView, TokenUsageView,
};
use super::push::PushManager;

pub(super) const GLOBAL_BROADCAST_CAPACITY: usize = 256;

pub struct SpawnedServerSession {
    pub engine: SessionEngine,
    pub projection: SessionEngineProjection,
    pub models: Vec<ModelOptionView>,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub context_branch: Option<String>,
    pub todos: Vec<TodoItemView>,
    pub token_usage: Option<TokenUsageView>,
    pub records: Vec<crate::event_store::TranscriptRecord>,
}

pub(crate) enum SessionLaunch {
    Create(SessionInitialSettings),
    Resume(String),
}

pub(crate) type ServerSessionFactory =
    Arc<dyn Fn(SessionLaunch) -> Result<SpawnedServerSession> + Send + Sync>;

#[derive(Clone)]
pub(super) enum ListUpdate {
    Status(Arc<SessionStatusChange>),
    Refresh,
}

struct ManagedSession {
    bridge: Arc<ServerBridge>,
    engine: Option<SessionEngine>,
}

impl ManagedSession {
    async fn join(self) {
        self.bridge.join().await;
        if let Some(engine) = self.engine
            && let Err(error) = engine.join().await
        {
            tracing::warn!(%error, "session engine shutdown failed");
        }
    }
}

enum Removal<'a> {
    Close(Option<&'a str>),
    Exited(&'a Arc<ServerBridge>),
    Delete,
}

struct SessionTemplate {
    workspace_dir: PathBuf,
    skills: Vec<SkillCardView>,
    push: Arc<PushManager>,
}

pub(crate) struct SessionManager {
    sessions: RwLock<HashMap<String, ManagedSession>>,
    default_session_id: RwLock<Option<String>>,
    closing: Mutex<HashMap<String, watch::Receiver<bool>>>,
    factory: Option<ServerSessionFactory>,
    template: Option<SessionTemplate>,
    global_tx: broadcast::Sender<ListUpdate>,
    shutdown_tx: watch::Sender<bool>,
}

impl SessionManager {
    #[cfg(test)]
    pub(crate) fn from_single(bridge: Arc<ServerBridge>) -> Arc<Self> {
        let initial_id = bridge.current_session_id();
        let global_tx = bridge.global_tx.clone();
        let (shutdown_tx, _) = watch::channel(false);
        let mut sessions = HashMap::new();
        sessions.insert(
            initial_id.clone(),
            ManagedSession {
                bridge: bridge.clone(),
                engine: None,
            },
        );
        let manager = Arc::new(Self {
            sessions: RwLock::new(sessions),
            default_session_id: RwLock::new(Some(initial_id)),
            closing: Mutex::new(HashMap::new()),
            factory: None,
            template: None,
            global_tx,
            shutdown_tx,
        });
        bridge.attach(&manager);
        manager
    }

    pub(crate) fn new(
        mut engine: SessionEngine,
        initial: ServerInitialState,
        push: Arc<PushManager>,
        factory: Option<ServerSessionFactory>,
    ) -> Arc<Self> {
        let (global_tx, _) = broadcast::channel(GLOBAL_BROADCAST_CAPACITY);
        let (shutdown_tx, _) = watch::channel(false);
        let template = SessionTemplate {
            workspace_dir: initial.workspace_dir.clone(),
            skills: initial.skills.clone(),
            push: push.clone(),
        };
        let session_id = initial.session_id.clone();
        let ingress = engine.take_ingress();
        let event_rx = engine.take_event_egress().into_receiver();
        let bridge =
            ServerBridge::start_with_shared(ingress, event_rx, initial, push, global_tx.clone());
        let mut sessions = HashMap::new();
        sessions.insert(
            session_id.clone(),
            ManagedSession {
                bridge: bridge.clone(),
                engine: Some(engine),
            },
        );
        let manager = Arc::new(Self {
            sessions: RwLock::new(sessions),
            default_session_id: RwLock::new(Some(session_id)),
            closing: Mutex::new(HashMap::new()),
            factory,
            template: Some(template),
            global_tx,
            shutdown_tx,
        });
        bridge.attach(&manager);
        manager
    }

    pub(crate) fn resolve_session_id(&self, requested: Option<&str>) -> Result<String, ApiError> {
        match requested.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("current") => Ok(self.bridge_for(None)?.current_session_id()),
            Some(other) => Ok(other.to_owned()),
        }
    }

    pub(crate) fn bridge_for(
        &self,
        requested: Option<&str>,
    ) -> Result<Arc<ServerBridge>, ApiError> {
        let normalized = requested.map(str::trim).filter(|s| !s.is_empty());
        let sessions = self.sessions.read().expect("sessions lock poisoned");
        match normalized {
            None | Some("current") => {
                let default_id = self
                    .default_session_id
                    .read()
                    .expect("default_session_id lock poisoned")
                    .clone();
                if let Some(entry) = default_id.as_ref().and_then(|id| sessions.get(id)) {
                    return Ok(entry.bridge.clone());
                }
                sessions
                    .values()
                    .next()
                    .map(|entry| entry.bridge.clone())
                    .ok_or_else(|| ApiError::not_found("no active session available"))
            }
            Some(id) => {
                if let Some(entry) = sessions.get(id)
                    && entry.bridge.current_session_id() == id
                {
                    return Ok(entry.bridge.clone());
                }
                if self.factory.is_none()
                    && let Some(entry) = sessions
                        .values()
                        .find(|entry| entry.bridge.current_session_id() == id)
                {
                    return Ok(entry.bridge.clone());
                }
                Err(ApiError::not_found(format!("session not loaded: {id}")))
            }
        }
    }

    pub(crate) fn command_bridge(
        &self,
        session_id: Option<&str>,
        instance_id: Option<&str>,
    ) -> Result<Arc<ServerBridge>, ApiError> {
        let session_id = session_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "current")
            .ok_or_else(|| ApiError::bad_request("session_id is required"))?;
        let bridge = self.bridge_for(Some(session_id))?;
        bridge.ensure_instance(instance_id)?;
        Ok(bridge)
    }

    pub(crate) async fn create_session(
        self: &Arc<Self>,
        settings: SessionInitialSettings,
    ) -> Result<Option<SessionActivatedResponse>, ApiError> {
        let Some(factory) = self.factory.clone() else {
            self.bridge_for(None)?.new_session()?;
            return Ok(None);
        };
        let spawned = tokio::task::spawn_blocking(move || factory(SessionLaunch::Create(settings)))
            .await
            .map_err(|error| ApiError::internal(format!("failed to create session: {error}")))?
            .map_err(|error| {
                if error.is::<InvalidInitialSetting>() {
                    ApiError::bad_request(format!("{error:#}"))
                } else {
                    ApiError::internal(format!("{error:#}"))
                }
            })?;

        let (_, bridge) = self.register_spawned_session(spawned)?;
        let snapshot = bridge.snapshot();
        bridge.notify_global_status();
        Ok(Some(snapshot.into()))
    }

    pub(crate) async fn open_session(
        self: &Arc<Self>,
        session_id: String,
    ) -> Result<Option<SessionActivatedResponse>, ApiError> {
        let session_id = session_id.trim().to_string();
        if session_id.is_empty() {
            return Err(ApiError::bad_request("session_id must not be empty"));
        }
        let Some(factory) = self.factory.clone() else {
            self.bridge_for(None)?.resume_session(session_id)?;
            return Ok(None);
        };

        if let Ok(existing) = self.bridge_for(Some(&session_id)) {
            let snapshot = existing.snapshot();
            *self
                .default_session_id
                .write()
                .expect("default_session_id lock poisoned") = Some(snapshot.session.id.clone());
            return Ok(Some(snapshot.into()));
        }

        let target = session_id.clone();
        let spawned = tokio::task::spawn_blocking(move || factory(SessionLaunch::Resume(target)))
            .await
            .map_err(|error| ApiError::internal(format!("failed to open session: {error}")))?
            .map_err(|error| {
                let message = error.to_string();
                if message.contains("not found") || message.contains("no session") {
                    ApiError::not_found(message)
                } else if message.contains("session transcript is already open for writing") {
                    ApiError::conflict(message)
                } else {
                    ApiError::internal(message)
                }
            })?;

        let (_, bridge) = self.register_spawned_session(spawned)?;
        let snapshot = bridge.snapshot();
        bridge.notify_global_status();
        Ok(Some(snapshot.into()))
    }

    fn register_spawned_session(
        self: &Arc<Self>,
        mut spawned: SpawnedServerSession,
    ) -> Result<(String, Arc<ServerBridge>), ApiError> {
        let template = self
            .template
            .as_ref()
            .ok_or_else(|| ApiError::internal("session manager missing template"))?;
        let session_id = spawned.projection.session_id.clone();

        {
            let sessions = self.sessions.read().expect("sessions lock poisoned");
            if let Some(existing) = sessions.get(&session_id) {
                let bridge = existing.bridge.clone();
                drop(sessions);
                let _ = spawned.engine.take_ingress().shutdown();
                *self
                    .default_session_id
                    .write()
                    .expect("default_session_id lock poisoned") = Some(session_id.clone());
                return Ok((session_id, bridge));
            }
        }

        let initial = ServerInitialState {
            workspace_dir: template.workspace_dir.clone(),
            session_id: session_id.clone(),
            session_title: spawned.projection.session_title.clone(),
            model_id: spawned.projection.model_id.clone(),
            model_label: spawned.projection.model_label.clone(),
            reasoning_effort: spawned.reasoning_effort,
            permission_mode: spawned.projection.permission_mode_label.clone(),
            fast_mode_tier: spawned.projection.fast_mode_tier,
            fake_client: spawned.projection.fake_client,
            redact_enabled: spawned.projection.redact_enabled,
            skills: template.skills.clone(),
            models: spawned.models,
        };
        let ingress = spawned.engine.take_ingress();
        let event_rx = spawned.engine.take_event_egress().into_receiver();
        let bridge = ServerBridge::start_with_shared(
            ingress,
            event_rx,
            initial,
            template.push.clone(),
            self.global_tx.clone(),
        );
        if spawned.context_branch.is_some()
            || !spawned.todos.is_empty()
            || spawned.token_usage.is_some()
            || !spawned.records.is_empty()
        {
            bridge.apply_resumed_metadata(
                spawned.context_branch,
                spawned.todos,
                spawned.token_usage,
                spawned.records,
            );
        }

        let mut sessions = self.sessions.write().expect("sessions lock poisoned");
        if let Some(existing) = sessions.get(&session_id) {
            let existing_bridge = existing.bridge.clone();
            drop(sessions);
            bridge.shutdown();
            *self
                .default_session_id
                .write()
                .expect("default_session_id lock poisoned") = Some(session_id.clone());
            return Ok((session_id, existing_bridge));
        }
        sessions.insert(
            session_id.clone(),
            ManagedSession {
                bridge: bridge.clone(),
                engine: Some(spawned.engine),
            },
        );
        *self
            .default_session_id
            .write()
            .expect("default_session_id lock poisoned") = Some(session_id.clone());
        drop(sessions);
        bridge.attach(self);
        Ok((session_id, bridge))
    }

    pub(crate) fn respond_permission(
        &self,
        request_id: &str,
        decision: PermissionDecisionKind,
    ) -> Result<(), ApiError> {
        let bridges = self.all_bridges();
        for bridge in bridges {
            if bridge.has_permission(request_id) {
                return bridge.respond_permission(request_id, decision);
            }
        }
        Err(ApiError::conflict(
            "permission request not found or already resolved",
        ))
    }

    pub(crate) fn respond_question(
        &self,
        request_id: &str,
        answers: Option<Vec<Vec<String>>>,
        cancel_reason: Option<String>,
    ) -> Result<(), ApiError> {
        let bridges = self.all_bridges();
        for bridge in bridges {
            if bridge.has_question(request_id) {
                return bridge.respond_question(request_id, answers, cancel_reason);
            }
        }
        Err(ApiError::conflict(
            "question request not found or already resolved",
        ))
    }

    pub(super) fn close_session(
        &self,
        id: &str,
        instance_id: Option<&str>,
    ) -> Result<(), ApiError> {
        self.remove(id, Removal::Close(instance_id))?
            .ok_or_else(|| ApiError::not_found(format!("session not loaded: {id}")))?;
        Ok(())
    }

    pub(super) fn engine_exited(&self, bridge: &Arc<ServerBridge>) {
        let id = bridge.current_session_id();
        if let Err(error) = self.remove(&id, Removal::Exited(bridge)) {
            tracing::warn!(?error, "failed to remove stopped session");
        }
    }

    pub(super) async fn prepare_delete_session(&self, id: &str) -> Result<bool, ApiError> {
        let Some(mut done) = self.remove(id, Removal::Delete)? else {
            return Ok(false);
        };
        done.wait_for(|&finished| finished)
            .await
            .map_err(|_| ApiError::internal("session cleanup interrupted"))?;
        Ok(true)
    }

    fn remove(
        &self,
        id: &str,
        removal: Removal<'_>,
    ) -> Result<Option<watch::Receiver<bool>>, ApiError> {
        if id == "current" {
            return Err(ApiError::conflict("an explicit session ID is required"));
        }
        let mut sessions = self.sessions.write().expect("sessions lock poisoned");
        let target = if self.factory.is_none() {
            sessions
                .iter()
                .find(|(_, entry)| entry.bridge.current_session_id() == id)
        } else {
            sessions.get_key_value(id)
        };
        let mut closing = self.closing.lock().expect("closing sessions lock poisoned");
        closing.retain(|_, done| !*done.borrow());
        let Some((key, entry)) = target else {
            return Ok(match removal {
                Removal::Delete => closing.get(id).cloned(),
                _ => None,
            });
        };
        match removal {
            Removal::Close(instance_id) => entry.bridge.ensure_instance(instance_id)?,
            Removal::Exited(bridge) if !Arc::ptr_eq(&entry.bridge, bridge) => return Ok(None),
            Removal::Delete if entry.bridge.status() != SessionRunStatus::Idle => {
                return Err(ApiError::conflict(
                    "cannot delete a session while a turn or compaction is running",
                ));
            }
            Removal::Delete | Removal::Exited(_) => {}
        }
        let key = key.clone();
        let removed = sessions.remove(&key).expect("matched session must exist");
        let mut default_id = self
            .default_session_id
            .write()
            .expect("default_session_id lock poisoned");
        if default_id.as_ref() == Some(&key) {
            *default_id = sessions.keys().next().cloned();
        }
        removed.bridge.shutdown();
        self.notify_inactive(id, false);
        let (finished, done) = watch::channel(false);
        closing.insert(id.to_owned(), done.clone());
        let refresh = !matches!(removal, Removal::Delete) && !removed.bridge.has_content();
        let updates = self.global_tx.clone();
        tokio::spawn(async move {
            removed.join().await;
            if refresh {
                let _ = updates.send(ListUpdate::Refresh);
            }
            finished.send_replace(true);
        });
        Ok(Some(done))
    }

    pub(super) fn notify_inactive(&self, id: &str, deleted: bool) {
        let _ = self
            .global_tx
            .send(ListUpdate::Status(Arc::new(SessionStatusChange {
                session_id: id.to_owned(),
                status: SessionRunStatus::Idle,
                title: None,
                pending_permissions_count: 0,
                pending_questions_count: 0,
                active: false,
                deleted,
                session: None,
            })));
    }

    pub(crate) fn live_session_summaries(&self) -> HashMap<String, SessionSummaryView> {
        let sessions = self.sessions.read().expect("sessions lock poisoned");
        sessions
            .values()
            .map(|entry| {
                let summary = entry.bridge.summary();
                (summary.id.clone(), summary)
            })
            .collect()
    }

    pub(super) fn subscribe_global(&self) -> broadcast::Receiver<ListUpdate> {
        self.global_tx.subscribe()
    }

    pub(crate) fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub(crate) fn refresh_runtime_status(&self, branch: Option<String>) {
        for bridge in self.all_bridges() {
            bridge.refresh_runtime_status(branch.clone());
        }
    }

    pub(crate) fn loaded_workspace(&self, session_id: &str) -> Option<PathBuf> {
        let sessions = self.sessions.read().expect("sessions lock poisoned");
        let entry = sessions.get(session_id).or_else(|| {
            sessions
                .values()
                .find(|entry| entry.bridge.current_session_id() == session_id)
        })?;
        Some(PathBuf::from(entry.bridge.snapshot().workspace_dir))
    }

    pub(crate) fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        for bridge in self.all_bridges() {
            bridge.shutdown();
        }
    }

    pub(crate) async fn join(&self) {
        let drained = {
            let mut sessions = self.sessions.write().expect("sessions lock poisoned");
            sessions.drain().map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        for entry in drained {
            entry.join().await;
        }
        let closing =
            std::mem::take(&mut *self.closing.lock().expect("closing sessions lock poisoned"));
        for (id, mut done) in closing {
            if done.wait_for(|&finished| finished).await.is_err() {
                tracing::warn!(session_id = %id, "session cleanup interrupted");
            }
        }
    }

    fn all_bridges(&self) -> Vec<Arc<ServerBridge>> {
        self.sessions
            .read()
            .expect("sessions lock poisoned")
            .values()
            .map(|entry| entry.bridge.clone())
            .collect()
    }
}
