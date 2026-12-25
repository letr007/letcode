use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Result;
use tokio::sync::watch;

use crate::session::settings::{InvalidInitialSetting, SessionInitialSettings};
use crate::session::{
    SessionEngine, SessionFactory, SessionLaunch, SessionManager, StartedSession,
};

use super::bridge::{ServerBridge, ServerInitialState};
use super::protocol::{ApiError, PermissionDecisionKind, SessionActivatedResponse, SkillCardView};
use super::push::PushManager;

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

struct Launcher {
    factory: SessionFactory,
    workspace_dir: PathBuf,
    skills: Vec<SkillCardView>,
    push: Arc<PushManager>,
}

pub(crate) struct WebSessions {
    sessions: RwLock<HashMap<String, ManagedSession>>,
    default_session_id: RwLock<Option<String>>,
    closing: Mutex<HashMap<String, watch::Receiver<bool>>>,
    launcher: Option<Arc<tokio::sync::Mutex<Launcher>>>,
    pub(super) manager: SessionManager,
    shutdown_tx: watch::Sender<bool>,
}

impl WebSessions {
    #[cfg(test)]
    pub(crate) fn from_single(bridge: Arc<ServerBridge>) -> Arc<Self> {
        let initial_id = bridge.current_session_id();
        let manager = bridge.session_manager();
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
            launcher: None,
            manager,
            shutdown_tx,
        });
        bridge.attach(&manager);
        manager
    }

    pub(crate) fn new(
        mut engine: SessionEngine,
        initial: ServerInitialState,
        push: Arc<PushManager>,
        factory: Option<SessionFactory>,
    ) -> Arc<Self> {
        let (shutdown_tx, _) = watch::channel(false);
        let launcher = factory.map(|factory| {
            Arc::new(tokio::sync::Mutex::new(Launcher {
                factory,
                workspace_dir: initial.workspace_dir.clone(),
                skills: initial.skills.clone(),
                push: push.clone(),
            }))
        });
        let session_id = initial.session_id.clone();
        let ingress = engine.take_ingress();
        let manager = ingress.manager().clone();
        let event_rx = engine.take_event_egress().into_receiver();
        let bridge = ServerBridge::start(ingress, event_rx, initial, push);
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
            launcher,
            manager,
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
                if self.launcher.is_none()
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
        self.launch(SessionLaunch::Create(settings)).await
    }

    pub(crate) async fn open_session(
        self: &Arc<Self>,
        session_id: String,
    ) -> Result<Option<SessionActivatedResponse>, ApiError> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err(ApiError::bad_request("session_id must not be empty"));
        }
        self.launch(SessionLaunch::Resume(session_id.into())).await
    }

    async fn launch(
        self: &Arc<Self>,
        launch: SessionLaunch,
    ) -> Result<Option<SessionActivatedResponse>, ApiError> {
        let Some(launcher) = &self.launcher else {
            let bridge = self.bridge_for(None)?;
            match launch {
                SessionLaunch::Create(_) => bridge.new_session().await?,
                SessionLaunch::Resume(id) => bridge.resume_session(id).await?,
            }
            return Ok(None);
        };
        let launcher = launcher.clone().lock_owned().await;
        if *self.shutdown_tx.borrow() {
            return Err(ApiError::conflict("workspace is shutting down"));
        }
        if let SessionLaunch::Resume(id) = &launch
            && let Ok(existing) = self.bridge_for(Some(id))
        {
            let snapshot = existing.snapshot();
            *self
                .default_session_id
                .write()
                .expect("default_session_id lock poisoned") = Some(snapshot.session.id.clone());
            return Ok(Some(snapshot.into()));
        }

        let sessions = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let restoring = matches!(launch, SessionLaunch::Resume(_));
            let spawned = (launcher.factory)(launch).map_err(|error| {
                let message = error.to_string();
                if error.is::<InvalidInitialSetting>() {
                    ApiError::bad_request(format!("{error:#}"))
                } else if restoring
                    && (message.contains("not found") || message.contains("no session"))
                {
                    ApiError::not_found(message)
                } else if restoring
                    && message.contains("session transcript is already open for writing")
                {
                    ApiError::conflict(message)
                } else {
                    ApiError::internal(format!("{error:#}"))
                }
            })?;
            let bridge = sessions.register_spawned_session(&launcher, spawned);
            Ok(Some(bridge.snapshot().into()))
        })
        .await
        .map_err(|error| ApiError::internal(format!("failed to start session: {error}")))?
    }

    fn register_spawned_session(
        self: &Arc<Self>,
        launcher: &Launcher,
        mut spawned: StartedSession,
    ) -> Arc<ServerBridge> {
        let session_id = spawned.projection.session_id.clone();
        let initial = ServerInitialState::for_session(
            launcher.workspace_dir.clone(),
            launcher.skills.clone(),
            spawned.projection,
            spawned.models,
            spawned.reasoning_effort,
        );
        let ingress = spawned.engine.take_ingress();
        let event_rx = spawned.engine.take_event_egress().into_receiver();
        let bridge = ServerBridge::start(ingress, event_rx, initial, launcher.push.clone());
        if let Some(restored) = spawned.restored {
            bridge.apply_resumed_metadata(restored);
        }

        let mut sessions = self.sessions.write().expect("sessions lock poisoned");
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
        if *self.shutdown_tx.borrow() {
            bridge.shutdown();
        }
        bridge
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
        let target = if self.launcher.is_none() {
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
            Removal::Delete => entry.bridge.close_for_delete()?,
            Removal::Exited(_) => {}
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
        if !matches!(removal, Removal::Delete) {
            removed.bridge.shutdown();
        }
        let (finished, done) = watch::channel(false);
        closing.insert(id.to_owned(), done.clone());
        tokio::spawn(async move {
            removed.join().await;
            finished.send_replace(true);
        });
        Ok(Some(done))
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
        if let Some(launcher) = &self.launcher {
            drop(launcher.lock().await);
        }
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
