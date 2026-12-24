use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use tokio::sync::{broadcast, watch};

use crate::request_builder::ModelReasoningEffort;
use crate::session::{SessionEngine, SessionEngineProjection};

use super::bridge::{ServerBridge, ServerInitialState};
use super::protocol::{
    ApiError, ModelOptionView, PermissionDecisionKind, SessionActivatedResponse, SessionRunStatus,
    SessionStatusChange, SessionSummaryView, SkillCardView, TodoItemView, TokenUsageView,
};
use super::push::PushManager;

const GLOBAL_BROADCAST_CAPACITY: usize = 256;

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

pub type ServerSessionFactory =
    Arc<dyn Fn(Option<String>) -> Result<SpawnedServerSession> + Send + Sync>;

pub(crate) struct RemovedLiveSession {
    pub bridge: Arc<ServerBridge>,
    pub engine: Option<SessionEngine>,
}

struct ManagedSession {
    bridge: Arc<ServerBridge>,
    engine: Option<SessionEngine>,
    created_at_ms: u64,
}

struct SessionTemplate {
    workspace_dir: PathBuf,
    skills: Vec<SkillCardView>,
    push: Arc<PushManager>,
}

pub(crate) struct SessionManager {
    sessions: RwLock<HashMap<String, ManagedSession>>,
    default_session_id: RwLock<String>,
    factory: Option<ServerSessionFactory>,
    template: Option<SessionTemplate>,
    next_request_id: Arc<AtomicU64>,
    global_tx: broadcast::Sender<SessionStatusChange>,
    shutdown_tx: watch::Sender<bool>,
}

impl SessionManager {
    #[cfg(test)]
    pub(crate) fn from_single(bridge: Arc<ServerBridge>) -> Arc<Self> {
        let initial_id = bridge.current_session_id();
        let (global_tx, _) = broadcast::channel(GLOBAL_BROADCAST_CAPACITY);
        let (shutdown_tx, _) = watch::channel(false);
        let mut sessions = HashMap::new();
        sessions.insert(
            initial_id.clone(),
            ManagedSession {
                bridge,
                engine: None,
                created_at_ms: now_unix_ms(),
            },
        );
        Arc::new(Self {
            sessions: RwLock::new(sessions),
            default_session_id: RwLock::new(initial_id),
            factory: None,
            template: None,
            next_request_id: Arc::new(AtomicU64::new(1)),
            global_tx,
            shutdown_tx,
        })
    }

    pub(crate) fn new(
        mut engine: SessionEngine,
        initial: ServerInitialState,
        push: Arc<PushManager>,
        factory: Option<ServerSessionFactory>,
    ) -> Arc<Self> {
        let (global_tx, _) = broadcast::channel(GLOBAL_BROADCAST_CAPACITY);
        let (shutdown_tx, _) = watch::channel(false);
        let next_request_id = Arc::new(AtomicU64::new(1));
        let template = SessionTemplate {
            workspace_dir: initial.workspace_dir.clone(),
            skills: initial.skills.clone(),
            push: push.clone(),
        };
        let session_id = initial.session_id.clone();
        let ingress = engine.take_ingress();
        let event_rx = engine.take_event_egress().into_receiver();
        let bridge = ServerBridge::start_with_shared(
            ingress,
            event_rx,
            initial,
            push,
            next_request_id.clone(),
            Some(global_tx.clone()),
        );
        let mut sessions = HashMap::new();
        sessions.insert(
            session_id.clone(),
            ManagedSession {
                bridge,
                engine: Some(engine),
                created_at_ms: now_unix_ms(),
            },
        );
        Arc::new(Self {
            sessions: RwLock::new(sessions),
            default_session_id: RwLock::new(session_id),
            factory,
            template: Some(template),
            next_request_id,
            global_tx,
            shutdown_tx,
        })
    }

    pub(crate) fn current_session_id(&self) -> String {
        if self.factory.is_none()
            && let Ok(sessions) = self.sessions.read()
            && let Some(entry) = sessions.values().next()
        {
            return entry.bridge.current_session_id();
        }
        self.default_session_id
            .read()
            .expect("default_session_id lock poisoned")
            .clone()
    }

    pub(crate) fn resolve_session_id(&self, requested: Option<&str>) -> String {
        match requested.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("current") => self.current_session_id(),
            Some(other) => other.to_string(),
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
                if let Some(entry) = sessions.get(&default_id) {
                    return Ok(entry.bridge.clone());
                }
                sessions
                    .values()
                    .next()
                    .map(|entry| entry.bridge.clone())
                    .ok_or_else(|| ApiError::not_found("no active session available"))
            }
            Some(id) => {
                if let Some(entry) = sessions.get(id) {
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

    pub(crate) fn loaded_bridge_for_mutation(
        &self,
        session_id: &str,
    ) -> Result<Arc<ServerBridge>, ApiError> {
        let trimmed = session_id.trim();
        if trimmed.is_empty() || trimmed == "current" {
            return self.bridge_for(None);
        }
        self.bridge_for(Some(trimmed))
            .map_err(|_| ApiError::conflict("session is not currently loaded"))
    }

    pub(crate) async fn create_session(
        &self,
    ) -> Result<Option<SessionActivatedResponse>, ApiError> {
        let Some(factory) = self.factory.clone() else {
            self.bridge_for(None)?.new_session()?;
            return Ok(None);
        };
        let spawned = tokio::task::spawn_blocking(move || factory(None))
            .await
            .map_err(|error| ApiError::internal(format!("failed to create session: {error}")))?
            .map_err(|error| ApiError::internal(error.to_string()))?;

        let (session_id, bridge) = self.register_spawned_session(spawned)?;
        let snapshot = bridge.snapshot();
        let _ = self.global_tx.send(bridge.status_change_snapshot());
        Ok(Some(SessionActivatedResponse {
            session_id,
            snapshot,
        }))
    }

    pub(crate) async fn open_session(
        &self,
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
            let resolved_id = existing.current_session_id();
            *self
                .default_session_id
                .write()
                .expect("default_session_id lock poisoned") = resolved_id.clone();
            return Ok(Some(SessionActivatedResponse {
                session_id: resolved_id,
                snapshot: existing.snapshot(),
            }));
        }

        let target = session_id.clone();
        let spawned = tokio::task::spawn_blocking(move || factory(Some(target)))
            .await
            .map_err(|error| ApiError::internal(format!("failed to open session: {error}")))?
            .map_err(|error| {
                let message = error.to_string();
                if message.contains("not found") || message.contains("no session") {
                    ApiError::not_found(message)
                } else {
                    ApiError::internal(message)
                }
            })?;

        let (resolved_id, bridge) = self.register_spawned_session(spawned)?;
        let snapshot = bridge.snapshot();
        let _ = self.global_tx.send(bridge.status_change_snapshot());
        Ok(Some(SessionActivatedResponse {
            session_id: resolved_id,
            snapshot,
        }))
    }

    fn register_spawned_session(
        &self,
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
                    .expect("default_session_id lock poisoned") = session_id.clone();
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
            redact_enabled: crate::redact::active().is_some(),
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
            self.next_request_id.clone(),
            Some(self.global_tx.clone()),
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
                .expect("default_session_id lock poisoned") = session_id.clone();
            return Ok((session_id, existing_bridge));
        }
        sessions.insert(
            session_id.clone(),
            ManagedSession {
                bridge: bridge.clone(),
                engine: Some(spawned.engine),
                created_at_ms: now_unix_ms(),
            },
        );
        drop(sessions);
        *self
            .default_session_id
            .write()
            .expect("default_session_id lock poisoned") = session_id.clone();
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

    pub(crate) async fn prepare_delete_session(
        &self,
        session_id: &str,
    ) -> Result<Option<RemovedLiveSession>, ApiError> {
        if session_id == "current" {
            return Err(ApiError::conflict("cannot delete the active session"));
        }

        let target_key = {
            let mut sessions = self.sessions.write().expect("sessions lock poisoned");
            let matched_key = if sessions.contains_key(session_id) {
                Some(session_id.to_string())
            } else if self.factory.is_none() {
                sessions
                    .iter()
                    .find(|(_, entry)| entry.bridge.current_session_id() == session_id)
                    .map(|(k, _)| k.clone())
            } else {
                None
            };
            let Some(key) = matched_key else {
                return Ok(None);
            };
            if self.factory.is_none() {
                return Err(ApiError::conflict("cannot delete the only active session"));
            }
            if sessions
                .get(&key)
                .is_some_and(|entry| entry.bridge.status() != SessionRunStatus::Idle)
            {
                return Err(ApiError::conflict(
                    "cannot delete a session while a turn or compaction is running",
                ));
            }
            if sessions.len() > 1 {
                let removed = sessions.remove(&key).expect("matched session must exist");
                let fallback_default = sessions.keys().next().cloned();
                drop(sessions);

                if let Some(next_id) = fallback_default {
                    let mut default_id = self
                        .default_session_id
                        .write()
                        .expect("default_session_id lock poisoned");
                    if *default_id == session_id || *default_id == key {
                        *default_id = next_id;
                    }
                }

                return Ok(Some(RemovedLiveSession {
                    bridge: removed.bridge,
                    engine: removed.engine,
                }));
            }
            key
        };

        let factory = self
            .factory
            .clone()
            .ok_or_else(|| ApiError::conflict("cannot delete the only active session"))?;
        let spawned = tokio::task::spawn_blocking(move || factory(None))
            .await
            .map_err(|error| {
                ApiError::internal(format!("failed to create replacement session: {error}"))
            })?
            .map_err(|error| ApiError::internal(error.to_string()))?;

        let (replacement_id, replacement_bridge) = self.register_spawned_session(spawned)?;
        if replacement_id == target_key {
            return Err(ApiError::internal(
                "replacement session collided with deleted session",
            ));
        }

        let outcome = {
            let mut sessions = self.sessions.write().expect("sessions lock poisoned");
            match sessions.get(&target_key) {
                None => {
                    let unused = (sessions.len() > 1)
                        .then(|| sessions.remove(&replacement_id))
                        .flatten();
                    let fallback = sessions.keys().next().cloned();
                    drop(sessions);
                    if let Some(next_id) = fallback {
                        let mut default_id = self
                            .default_session_id
                            .write()
                            .expect("default_session_id lock poisoned");
                        if *default_id == replacement_id {
                            *default_id = next_id;
                        }
                    }
                    Err((unused, None))
                }
                Some(entry) if entry.bridge.status() != SessionRunStatus::Idle => {
                    let unused = (sessions.len() > 1)
                        .then(|| sessions.remove(&replacement_id))
                        .flatten();
                    drop(sessions);
                    *self
                        .default_session_id
                        .write()
                        .expect("default_session_id lock poisoned") = target_key.clone();
                    Err((
                        unused,
                        Some(ApiError::conflict(
                            "cannot delete a session while a turn or compaction is running",
                        )),
                    ))
                }
                Some(_) => {
                    let removed = sessions
                        .remove(&target_key)
                        .expect("matched session must exist");
                    let fallback_default = if sessions.contains_key(&replacement_id) {
                        Some(replacement_id.clone())
                    } else {
                        sessions.keys().next().cloned()
                    };
                    drop(sessions);
                    if let Some(next_id) = fallback_default {
                        let mut default_id = self
                            .default_session_id
                            .write()
                            .expect("default_session_id lock poisoned");
                        if *default_id == session_id || *default_id == target_key {
                            *default_id = next_id;
                        }
                    }
                    Ok(RemovedLiveSession {
                        bridge: removed.bridge,
                        engine: removed.engine,
                    })
                }
            }
        };

        match outcome {
            Ok(removed) => {
                let _ = self
                    .global_tx
                    .send(replacement_bridge.status_change_snapshot());
                Ok(Some(removed))
            }
            Err((unused, error)) => {
                if let Some(unused) = unused {
                    unused.bridge.shutdown();
                    unused.bridge.join().await;
                    if let Some(engine) = unused.engine {
                        let _ = engine.join().await;
                    }
                }
                match error {
                    Some(err) => Err(err),
                    None => Ok(None),
                }
            }
        }
    }

    pub(crate) fn notify_session_deleted(&self, session_id: &str) {
        let _ = self.global_tx.send(SessionStatusChange {
            session_id: session_id.to_string(),
            status: SessionRunStatus::Idle,
            title: None,
            pending_permissions_count: 0,
            pending_questions_count: 0,
            deleted: true,
        });
    }

    pub(crate) fn live_statuses(&self) -> HashMap<String, SessionStatusChange> {
        let sessions = self.sessions.read().expect("sessions lock poisoned");
        sessions
            .values()
            .map(|entry| {
                let change = entry.bridge.status_change_snapshot();
                (change.session_id.clone(), change)
            })
            .collect()
    }

    pub(crate) fn live_session_summaries(&self) -> Vec<SessionSummaryView> {
        let sessions = self.sessions.read().expect("sessions lock poisoned");
        sessions
            .values()
            .map(|entry| {
                let snapshot = entry.bridge.snapshot();
                let has_accepted_prompt = entry.bridge.has_unconfirmed_submission();
                let is_empty_draft = snapshot.session.title.is_none()
                    && snapshot.session.status == SessionRunStatus::Idle
                    && snapshot.active_turn.is_none()
                    && snapshot.shells.is_empty()
                    && snapshot.queued_prompts.is_empty()
                    && snapshot.pending_permissions.is_empty()
                    && snapshot.pending_questions.is_empty()
                    && !has_accepted_prompt;
                SessionSummaryView {
                    id: snapshot.session.id,
                    title: snapshot.session.title,
                    model: Some(snapshot.settings.model_id),
                    workspace_root: Some(snapshot.workspace_dir),
                    updated_at_ms: Some(entry.created_at_ms),
                    archived: false,
                    status: snapshot.session.status,
                    pending_permissions_count: snapshot.pending_permissions.len(),
                    pending_questions_count: snapshot.pending_questions.len(),
                    active: true,
                    is_empty_draft,
                }
            })
            .collect()
    }

    pub(crate) fn subscribe_global(&self) -> broadcast::Receiver<SessionStatusChange> {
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

    pub(crate) fn set_redact_enabled(&self, enabled: bool) {
        for bridge in self.all_bridges() {
            bridge.set_redact_enabled(enabled);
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
        let _ = self.shutdown_tx.send(true);
        let loaded = {
            let sessions = self.sessions.read().expect("sessions lock poisoned");
            sessions
                .iter()
                .map(|(session_id, entry)| (session_id.clone(), entry.bridge.clone()))
                .collect::<Vec<_>>()
        };
        for (session_id, bridge) in loaded {
            crate::tool::background::end_session(&session_id);
            bridge.shutdown();
        }
    }

    pub(crate) async fn join(&self) {
        let drained = {
            let mut sessions = self.sessions.write().expect("sessions lock poisoned");
            sessions.drain().map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        for entry in drained {
            entry.bridge.join().await;
            if let Some(engine) = entry.engine
                && let Err(error) = engine.join().await
            {
                tracing::warn!(%error, "session engine shutdown failed");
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

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
