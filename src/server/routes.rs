use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};

use axum::extract::rejection::PathRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, delete, get, patch, post};
use axum::{Json, Router};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use crate::event_store::{
    TranscriptEvent, TranscriptRecord, read_child_session_records_allow_partial_tail, read_records,
};
use crate::projection::{
    SessionContextCursor, SessionHistoryEntryKind, project_session_history_tree,
    selected_source_records,
};
use crate::session::archive::{delete_session_family, merged_session_summaries};
use crate::session::child_view::project_session_members;
use crate::session::lifecycle::ResolveSessionError;
use crate::session::resolve_session_prefix;
use crate::user_content::{
    AttachmentMedia, MAX_BINARY_ATTACHMENT_BYTES, UserAttachment, UserMessageContent,
    UserMessagePart,
};

#[cfg(test)]
use super::assets;
use super::auth::{
    AuthError, AuthManager, build_clear_cookie, build_session_cookie, is_secure_request,
    random_token,
};
use super::bridge::ReplayResult;
use super::manager::SessionManager;
use super::protocol::{
    AgentsCatalogResponse, ApiError, AttachmentUploadResponse, ChildSessionMessagesResponse,
    ChildSessionView, ChildSessionsResponse, ConfigEdits, ConfigEntryView, ConfigSnapshotResponse,
    ExpertAgentView, HealthResponse, HistoryAttachmentView, HistoryDraft, HistoryEntryView,
    HistoryMessageView, HistoryToolView, LoginRequest, NavigateHistoryRequest, PROTOCOL_VERSION,
    PairExchangeRequest, PermissionDecisionRequest, ProviderConfigView, ProviderModelConfigView,
    ProviderModelsResponse, PushSubscriptionRequest, PushUnsubscribeRequest, QuestionAnswerRequest,
    RemoteModelView, RenameSessionRequest, RetryMessageRequest, SelectHistoryRequest,
    SelectHistoryResponse, SessionHistoryResponse, SessionListResponse, SessionMessagesResponse,
    SessionRunStatus, SessionSummaryView, ShellListResponse, ShellStatus, ShellView,
    SubagentResultView, SubmitPromptRequest, SubmitShellRequest, UpdateConfigRequest,
    UpdateExpertModelsRequest, UpdateSettingsRequest, UpsertProviderRequest,
    VapidPublicKeyResponse,
};
use super::push::PushManager;

const MAX_STORED_ATTACHMENTS: usize = 32;
const ATTACHMENT_TTL: Duration = Duration::from_secs(30 * 60);
const SSE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);
pub(super) const DEFAULT_MESSAGES_LIMIT: usize = 50;
const MAX_MESSAGES_LIMIT: usize = 200;

#[derive(Clone)]
pub(crate) struct AppState {
    pub auth: Arc<AuthManager>,
    pub sessions: Arc<SessionManager>,
    #[cfg(test)]
    pub push: Arc<PushManager>,
    pub attachments: Arc<AttachmentStore>,
    pub config_path: PathBuf,
    pub sessions_dir: PathBuf,
    pub workspace_dir: PathBuf,
    #[cfg(test)]
    pub web_enabled: bool,
}

struct StoredAttachment {
    session_id: Option<String>,
    attachment: UserAttachment,
    created_at: Instant,
}

#[derive(Default)]
pub(crate) struct AttachmentStore {
    items: Mutex<HashMap<String, StoredAttachment>>,
}

struct PreparedAttachment {
    attachment: UserAttachment,
    upload: AttachmentUploadResponse,
}

impl PreparedAttachment {
    fn new(attachment: UserAttachment, size_bytes: usize) -> Result<Self, ApiError> {
        let token = random_token(12).map_err(|error| ApiError::internal(error.to_string()))?;
        Ok(Self {
            upload: AttachmentUploadResponse {
                attachment_id: format!("att-{token}"),
                label: attachment.label.clone(),
                mime: attachment.mime.clone(),
                size_bytes,
            },
            attachment,
        })
    }
}

impl AttachmentStore {
    fn install(
        &self,
        session_id: Option<&str>,
        prepared: Vec<PreparedAttachment>,
    ) -> Vec<AttachmentUploadResponse> {
        let mut items = self.items.lock().expect("attachments lock poisoned");
        let now = Instant::now();
        items.retain(|_, item| now.saturating_duration_since(item.created_at) <= ATTACHMENT_TTL);
        while items.len() + prepared.len() > MAX_STORED_ATTACHMENTS {
            if let Some(oldest) = items
                .iter()
                .min_by_key(|(_, item)| item.created_at)
                .map(|(k, _)| k.clone())
            {
                items.remove(&oldest);
            }
        }
        let mut uploads = Vec::with_capacity(prepared.len());
        for PreparedAttachment { upload, attachment } in prepared {
            items.insert(
                upload.attachment_id.clone(),
                StoredAttachment {
                    session_id: session_id.map(str::to_owned),
                    attachment,
                    created_at: now,
                },
            );
            uploads.push(upload);
        }
        uploads
    }

    fn submit_with_attachments(
        &self,
        session_id: &str,
        ids: &[String],
        submit: impl FnOnce(Vec<UserAttachment>) -> Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        if ids.is_empty() {
            return submit(Vec::new());
        }
        let now = Instant::now();
        let mut items = self.items.lock().expect("attachments lock poisoned");
        items.retain(|_, item| now.saturating_duration_since(item.created_at) <= ATTACHMENT_TTL);
        let mut distinct = HashSet::new();
        let mut attachments = Vec::with_capacity(ids.len());
        for id in ids {
            if !distinct.insert(id) {
                continue;
            }
            let item = items
                .get(id)
                .filter(|item| {
                    item.session_id
                        .as_deref()
                        .is_none_or(|owner| owner == session_id)
                })
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "attachment_expired",
                        format!("attachment '{id}' not found or expired"),
                    )
                    .with_details(serde_json::json!({"attachment_id": id}))
                })?;
            attachments.push(item.attachment.clone());
        }
        submit(attachments)?;
        for id in distinct {
            items.remove(id);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct GlobalState {
    pub auth: Arc<AuthManager>,
    pub push: Arc<PushManager>,
    pub config_path: PathBuf,
    pub web_enabled: bool,
    pub config_write: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) fn build_global_router(state: GlobalState) -> Router {
    let public_api = Router::new()
        .route("/v1/health", get(global_health))
        .route("/v1/auth/pair", post(global_auth_pair))
        .route("/v1/auth/login", post(global_auth_login));

    let protected_api = Router::new()
        .route("/v1/auth/logout", post(global_auth_logout))
        .route("/v1/agents", get(global_get_agents))
        .route(
            "/v1/agents/{name}/models",
            patch(global_update_agent_models),
        )
        .route(
            "/v1/config",
            get(global_get_config).patch(global_update_config),
        )
        .route(
            "/v1/config/provider-models",
            post(global_list_provider_models),
        )
        .route(
            "/v1/push/vapid-public-key",
            get(global_get_vapid_public_key),
        )
        .route(
            "/v1/push/subscriptions",
            post(global_subscribe_push).delete(global_unsubscribe_push),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_global_auth,
        ));

    Router::new()
        .merge(public_api)
        .merge(protected_api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            global_origin_and_cors,
        ))
        .with_state(state)
}

fn worker_routes(settings: MethodRouter<AppState>) -> Router<AppState> {
    Router::new()
        .route("/v1/state", get(get_state))
        .route("/v1/events", get(sse_events))
        .route(
            "/v1/attachments",
            post(upload_attachment).layer(DefaultBodyLimit::max(
                MAX_BINARY_ATTACHMENT_BYTES + 256 * 1024,
            )),
        )
        .route("/v1/prompts", post(submit_prompt))
        .route("/v1/prompts/{submission_id}", delete(cancel_prompt))
        .route("/v1/shells", get(list_shells).post(submit_shell))
        .route("/v1/shells/{shell_id}", delete(cancel_shell))
        .route("/v1/interrupt", post(interrupt_turn))
        .route("/v1/tasks/{kind}/{id}", delete(cancel_task))
        .route("/v1/permissions/{request_id}", post(respond_permission))
        .route("/v1/questions/{request_id}", post(respond_question))
        .route("/v1/sessions", get(list_sessions).post(create_session))
        .route("/v1/sessions/{id}/resume", post(resume_session))
        .route(
            "/v1/sessions/{id}",
            patch(rename_session).delete(delete_session),
        )
        .route("/v1/sessions/{id}/messages", get(get_session_messages))
        .route(
            "/v1/sessions/{id}/messages/{message_id}/retry",
            post(retry_message),
        )
        .route(
            "/v1/sessions/{id}/attachments/{attachment_id}",
            get(get_session_attachment),
        )
        .route("/v1/sessions/{id}/children", get(get_session_children))
        .route(
            "/v1/sessions/{id}/children/{child_id}/messages",
            get(get_child_session_messages),
        )
        .route("/v1/sessions/{id}/history", get(get_session_history))
        .route(
            "/v1/sessions/{id}/history/select",
            post(select_history_entry),
        )
        .route("/v1/sessions/{id}/navigate", post(navigate_history))
        .route("/v1/sessions/{id}/undo", post(undo_turn))
        .route("/v1/sessions/{id}/redo", post(redo_turn))
        .route("/v1/sessions/{id}/compact", post(compact_session))
        .route("/v1/settings", settings)
        .route("/v1/agents", get(get_agents))
        .route("/v1/usage", get(get_usage_report))
}

pub(crate) fn build_worker_router(state: AppState) -> Router {
    worker_routes(patch(update_worker_settings))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            ensure_session_workspace,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_auth_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            origin_and_cors_middleware,
        ))
        .with_state(state)
}

#[cfg(test)]
pub(crate) fn build_router(state: AppState) -> Router {
    let public_api = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/auth/pair", post(auth_pair))
        .route("/v1/auth/login", post(auth_login));

    let protected_api = worker_routes(patch(update_settings))
        .route("/v1/auth/logout", post(auth_logout))
        .route("/v1/config", get(get_config).patch(update_config))
        .route("/v1/push/vapid-public-key", get(get_vapid_public_key))
        .route(
            "/v1/push/subscriptions",
            post(subscribe_push).delete(unsubscribe_push),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            ensure_session_workspace,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_auth_middleware,
        ));

    let mut router = Router::new().merge(public_api).merge(protected_api);
    if state.web_enabled {
        router = router.fallback(assets::serve_web_asset);
    }

    router
        .layer(middleware::from_fn_with_state(
            state.clone(),
            origin_and_cors_middleware,
        ))
        .with_state(state)
}

async fn origin_and_cors_middleware(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    origin_and_cors(state.auth.as_ref(), request, next).await
}

pub(crate) async fn global_origin_and_cors(
    State(state): State<GlobalState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    origin_and_cors(state.auth.as_ref(), request, next).await
}

async fn origin_and_cors(
    auth: &AuthManager,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let allowed_cors = auth.allowed_cors_origin(&headers).map(str::to_string);

    if method == Method::OPTIONS {
        let Some(origin) = allowed_cors else {
            return StatusCode::FORBIDDEN.into_response();
        };
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(response.headers_mut(), &origin);
        return response;
    }

    let is_mutating = matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if is_mutating && !auth.check_origin_allowed(&headers) {
        return ApiError::forbidden("cross-origin state-changing request rejected").into_response();
    }

    let mut response = next.run(request).await;
    if let Some(origin) = allowed_cors {
        apply_cors_headers(response.headers_mut(), &origin);
    }
    response
}

fn apply_cors_headers(headers: &mut HeaderMap, origin: &str) {
    if let Ok(value) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PATCH, DELETE, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Authorization, Content-Type, Last-Event-ID"),
        );
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    }
}

async fn require_auth_middleware(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if !state.auth.is_authorized(request.headers()) {
        return ApiError::unauthorized("authentication required").into_response();
    }
    next.run(request).await
}

pub(crate) async fn require_global_auth(
    State(state): State<GlobalState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if !state.auth.is_authorized(request.headers()) {
        return ApiError::unauthorized("authentication required").into_response();
    }
    next.run(request).await
}

async fn ensure_session_workspace(
    State(state): State<AppState>,
    params: Result<AxumPath<HashMap<String, String>>, PathRejection>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let ids = match params {
        Ok(AxumPath(params)) => session_ids_from_params(&params),
        Err(_) => Vec::new(),
    };
    for session_id in ids {
        if let Err(error) = ensure_session_id_in_workspace(&state, &session_id).await {
            return error.into_response();
        }
    }
    next.run(request).await
}

async fn ensure_session_id_in_workspace(
    state: &AppState,
    session_id: &str,
) -> Result<(), ApiError> {
    if session_id == "current" {
        return Ok(());
    }
    let expected = crate::event_store::workspace_root(&state.workspace_dir);
    if let Some(workspace) = state.sessions.loaded_workspace(session_id) {
        if crate::event_store::workspace_root(&workspace) != expected {
            return Err(ApiError::not_found("session not found in this workspace"));
        }
        return Ok(());
    }
    let sessions_dir = state.sessions_dir.clone();
    let query = session_id.to_string();
    let workspace =
        tokio::task::spawn_blocking(move || session_record_workspace(&sessions_dir, &query))
            .await
            .map_err(|error| {
                ApiError::internal(format!("session workspace check join failed: {error}"))
            })?
            .map_err(|error| {
                ApiError::internal(format!("failed to resolve session workspace: {error:#}"))
            })?;
    if let Some(workspace) = workspace
        && workspace != expected
    {
        return Err(ApiError::not_found("session not found in this workspace"));
    }
    Ok(())
}

fn session_ids_from_params(params: &HashMap<String, String>) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(session_id) = params.get("id").filter(|id| !id.is_empty()) {
        ids.push(session_id.clone());
    }
    if let Some(child_id) = params.get("child_id").filter(|id| !id.is_empty()) {
        ids.push(child_id.clone());
    }
    ids
}

fn session_record_workspace(sessions_dir: &Path, query: &str) -> anyhow::Result<Option<String>> {
    let resolved = if sessions_dir.join(format!("{query}.jsonl")).is_file() {
        query.to_string()
    } else {
        match resolve_session_prefix(sessions_dir, query) {
            Ok(session_id) => session_id,
            Err(ResolveSessionError::ListFailed(error)) => return Err(error),
            Err(_) => return Ok(None),
        }
    };
    let path = sessions_dir.join(format!("{resolved}.jsonl"));
    if path.is_file() {
        return Ok(read_records(&path)?
            .into_iter()
            .find_map(|record| match record.event {
                TranscriptEvent::SessionWorkspace { root } => Some(root),
                _ => None,
            }));
    }
    Ok(merged_session_summaries(sessions_dir)?
        .into_iter()
        .find(|summary| summary.session_id == resolved)
        .and_then(|summary| summary.workspace))
}

#[cfg(test)]
async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    health_response(state.web_enabled)
}

async fn global_health(State(state): State<GlobalState>) -> Json<HealthResponse> {
    health_response(state.web_enabled)
}

fn health_response(web_enabled: bool) -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
        protocol_version: PROTOCOL_VERSION,
        web_enabled,
    })
}

#[cfg(test)]
async fn auth_pair(
    State(state): State<AppState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(payload): Json<PairExchangeRequest>,
) -> Result<Response, ApiError> {
    auth_pair_response(&state.auth, &headers, addr, payload)
}

async fn global_auth_pair(
    State(state): State<GlobalState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(payload): Json<PairExchangeRequest>,
) -> Result<Response, ApiError> {
    auth_pair_response(&state.auth, &headers, addr, payload)
}

fn auth_pair_response(
    auth: &AuthManager,
    headers: &HeaderMap,
    addr: SocketAddr,
    payload: PairExchangeRequest,
) -> Result<Response, ApiError> {
    let session_id = auth
        .exchange_pair_code(&payload.code, addr.ip())
        .map_err(map_auth_error)?;
    let cookie = build_session_cookie(&session_id, is_secure_request(headers));
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

#[cfg(test)]
async fn auth_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(payload): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    auth_login_response(&state.auth, &headers, addr, payload)
}

async fn global_auth_login(
    State(state): State<GlobalState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(payload): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    auth_login_response(&state.auth, &headers, addr, payload)
}

fn auth_login_response(
    auth: &AuthManager,
    headers: &HeaderMap,
    addr: SocketAddr,
    payload: LoginRequest,
) -> Result<Response, ApiError> {
    let session_id = auth
        .login_with_token(&payload.token, addr.ip())
        .map_err(map_auth_error)?;
    let cookie = build_session_cookie(&session_id, is_secure_request(headers));
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

#[cfg(test)]
async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    auth_logout_response(&state.auth, &headers)
}

async fn global_auth_logout(State(state): State<GlobalState>, headers: HeaderMap) -> Response {
    auth_logout_response(&state.auth, &headers)
}

fn auth_logout_response(auth: &AuthManager, headers: &HeaderMap) -> Response {
    auth.logout(headers);
    let cookie = build_clear_cookie(is_secure_request(headers));
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
}

#[derive(Deserialize, Default)]
struct SessionQuery {
    instance_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

async fn get_state(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
) -> Result<Json<super::protocol::ServerSnapshot>, ApiError> {
    let bridge = state.sessions.bridge_for(query.session_id.as_deref())?;
    let workspace_dir = state.workspace_dir.clone();
    let branch = tokio::task::spawn_blocking(move || {
        super::bridge::read_workspace_git_branch(&workspace_dir)
    })
    .await
    .ok()
    .flatten();
    state.sessions.refresh_runtime_status(branch);
    Ok(Json(bridge.snapshot()))
}

#[derive(Deserialize)]
struct EventsQuery {
    instance_id: Option<String>,
    after_seq: Option<u64>,
    #[serde(default)]
    session_id: Option<String>,
}

async fn sse_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<EventsQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let bridge = state.sessions.bridge_for(query.session_id.as_deref())?;
    let header_cursor = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.trim().parse::<u64>().ok());
    let after_seq = header_cursor.or(query.after_seq);

    let guard = bridge.register_sse_client();
    let (instance_id, latest_seq, replay, mut rx) =
        bridge.replay_and_subscribe(query.instance_id.as_deref(), after_seq);
    let mut global_rx = state.sessions.subscribe_global();
    let mut shutdown_rx = bridge.subscribe_shutdown();
    let mut manager_shutdown_rx = state.sessions.subscribe_shutdown();
    let (tx, stream_rx) = mpsc::channel::<Result<Event, Infallible>>(128);

    tokio::spawn(async move {
        let _guard = guard;
        if *shutdown_rx.borrow() || *manager_shutdown_rx.borrow() {
            return;
        }
        let mut last_sent_seq = match replay {
            None => {
                let data =
                    json!({ "instance_id": instance_id, "latest_seq": latest_seq }).to_string();
                let event = Event::default()
                    .event("connected")
                    .id(latest_seq.to_string())
                    .data(data);
                if !send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event)
                    .await
                {
                    return;
                }
                latest_seq
            }
            Some(ReplayResult::ResyncRequired { latest_seq, reason }) => {
                let data = json!({ "instance_id": instance_id, "latest_seq": latest_seq, "reason": reason }).to_string();
                let event = Event::default().event("resync_required").data(data);
                send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event).await;
                return;
            }
            Some(ReplayResult::Events(events)) => {
                let mut cursor = after_seq.unwrap_or(0);
                for envelope in events {
                    cursor = envelope.seq;
                    if let Ok(data) = serde_json::to_string(envelope.as_ref()) {
                        let event = Event::default()
                            .event(envelope.event_type.as_str())
                            .id(envelope.seq.to_string())
                            .data(data);
                        if !send_sse_or_shutdown(
                            &tx,
                            &mut shutdown_rx,
                            &mut manager_shutdown_rx,
                            event,
                        )
                        .await
                        {
                            return;
                        }
                    }
                }
                let data = json!({ "instance_id": instance_id, "latest_seq": cursor }).to_string();
                let event = Event::default()
                    .event("connected")
                    .id(cursor.to_string())
                    .data(data);
                if !send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event)
                    .await
                {
                    return;
                }
                cursor
            }
        };

        loop {
            tokio::select! {
                _ = async {
                    let _ = shutdown_rx.wait_for(|&stopped| stopped).await;
                } => break,
                _ = async {
                    let _ = manager_shutdown_rx.wait_for(|&stopped| stopped).await;
                } => break,
                _ = tx.closed() => break,
                received = rx.recv() => {
                    match received {
                        Ok(envelope) => {
                            if envelope.instance_id != instance_id {
                                let event = Event::default().event("resync_required").data(json!({
                                    "instance_id": envelope.instance_id,
                                    "latest_seq": envelope.seq,
                                    "reason": "instance_changed",
                                }).to_string());
                                send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event).await;
                                break;
                            }
                            if envelope.seq <= last_sent_seq {
                                continue;
                            }
                            last_sent_seq = envelope.seq;
                            if let Ok(data) = serde_json::to_string(envelope.as_ref()) {
                                let event = Event::default()
                                    .event(envelope.event_type.as_str())
                                    .id(envelope.seq.to_string())
                                    .data(data);
                                if !send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event).await {
                                    break;
                                }
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            let snapshot = bridge.snapshot();
                            let data = json!({
                                "instance_id": snapshot.instance_id,
                                "latest_seq": snapshot.latest_seq,
                                "reason": "stream_lagged",
                            })
                            .to_string();
                            let event = Event::default().event("resync_required").data(data);
                            send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event).await;
                            break;
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
                global_received = global_rx.recv() => {
                    match global_received {
                        Ok(change) => {
                            if let Ok(data) = serde_json::to_string(&change) {
                                let event = Event::default()
                                    .event("session_status_changed")
                                    .data(data);
                                if !send_sse_or_shutdown(&tx, &mut shutdown_rx, &mut manager_shutdown_rx, event).await {
                                    break;
                                }
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => {}
                    }
                }
            }
        }
    });

    Ok(Sse::new(MpscEventStream(stream_rx)).keep_alive(
        KeepAlive::new()
            .interval(SSE_HEARTBEAT_INTERVAL)
            .text("ping"),
    ))
}

async fn send_sse_or_shutdown(
    tx: &mpsc::Sender<Result<Event, Infallible>>,
    shutdown_rx: &mut tokio::sync::watch::Receiver<bool>,
    manager_shutdown_rx: &mut tokio::sync::watch::Receiver<bool>,
    event: Event,
) -> bool {
    tokio::select! {
        biased;
        _ = async {
            let _ = shutdown_rx.wait_for(|&stopped| stopped).await;
        } => false,
        _ = async {
            let _ = manager_shutdown_rx.wait_for(|&stopped| stopped).await;
        } => false,
        sent = tx.send(Ok(event)) => sent.is_ok(),
    }
}

struct MpscEventStream(mpsc::Receiver<Result<Event, Infallible>>);

impl Stream for MpscEventStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

async fn upload_attachment(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<AttachmentUploadResponse>), ApiError> {
    if let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("invalid multipart payload: {error}")))?
    {
        let label = field
            .file_name()
            .map(str::to_string)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "attachment".to_string());
        let raw_mime = field
            .content_type()
            .map(str::to_string)
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let media = AttachmentMedia::classify(label, &raw_mime)
            .map_err(|rejection| ApiError::bad_request(rejection.to_string()))?;
        let bytes = field
            .bytes()
            .await
            .map_err(|error| ApiError::bad_request(format!("failed to read upload: {error}")))?;
        let size_bytes = bytes.len();
        let attachment = media
            .into_attachment(&bytes)
            .map_err(|rejection| ApiError::bad_request(rejection.to_string()))?;
        let upload = PreparedAttachment::new(attachment, size_bytes)?;
        return Ok((
            StatusCode::CREATED,
            Json(state.attachments.install(None, vec![upload]).remove(0)),
        ));
    }
    Err(ApiError::bad_request("multipart form contained no file"))
}

async fn submit_prompt(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    Json(payload): Json<SubmitPromptRequest>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(payload.session_id.as_deref(), query.instance_id.as_deref())?;
    let submission_id = payload.submission_id.trim().to_owned();
    let key = submission_id.clone();
    Arc::clone(&bridge)
        .submit_once(&key, async move {
            let session_id = bridge.current_session_id();
            let mut selected_skills = Vec::new();
            let mut seen = HashSet::new();
            for skill in &payload.selected_skills {
                let name = skill.trim();
                if !name.is_empty() && seen.insert(name) {
                    selected_skills.push(name.to_owned());
                }
            }
            let mut skill_material = Vec::new();
            if let Some(source) = &payload.history_skills {
                let owner = session_id.clone();
                let entry_id = source.entry_id.clone();
                let sessions_dir = state.sessions_dir.clone();
                let original = tokio::task::spawn_blocking(move || {
                    history_user_message(&sessions_dir, &owner, &entry_id)
                        .map(|content| content.map(|content| content.skill_material))
                })
                .await
                .map_err(|error| {
                    ApiError::internal(format!("history skills read join failed: {error}"))
                })??
                .ok_or_else(|| {
                    ApiError::bad_request("history_skills must reference a user message")
                })?;
                let mut retained = source
                    .names
                    .iter()
                    .map(String::as_str)
                    .collect::<HashSet<_>>();
                for skill in original {
                    if seen.contains(skill.name.as_str()) && retained.remove(skill.name.as_str()) {
                        skill_material.push(skill);
                    }
                }
                if !retained.is_empty() {
                    return Err(ApiError::bad_request(
                        "retained skills must be selected in both messages",
                    ));
                }
            }
            let bridge = state
                .sessions
                .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
            state.attachments.submit_with_attachments(
                &session_id,
                &payload.attachment_ids,
                |attachments| {
                    let mut content = UserMessageContent::new(payload.text, attachments)
                        .with_selected_skills(selected_skills);
                    content.skill_material = skill_material;
                    bridge.submit_prompt(submission_id, content, payload.history_skills)
                },
            )
        })
        .await?;
    Ok(StatusCode::ACCEPTED)
}

async fn cancel_prompt(
    State(state): State<AppState>,
    AxumPath(submission_id): AxumPath<String>,
    Query(query): Query<SessionQuery>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(query.session_id.as_deref(), query.instance_id.as_deref())?;
    bridge.cancel_queued_prompt(submission_id)?;
    Ok(StatusCode::ACCEPTED)
}

async fn submit_shell(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    Json(payload): Json<SubmitShellRequest>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(payload.session_id.as_deref(), query.instance_id.as_deref())?;
    bridge.submit_shell(payload.id, payload.command).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn cancel_shell(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<SessionQuery>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(query.session_id.as_deref(), query.instance_id.as_deref())?;
    bridge.cancel_shell(id)?;
    Ok(StatusCode::ACCEPTED)
}

async fn cancel_task(
    State(state): State<AppState>,
    AxumPath((kind, id)): AxumPath<(String, String)>,
    Query(query): Query<SessionQuery>,
) -> Result<StatusCode, ApiError> {
    use super::protocol::RunningTaskKind;
    let kind = match kind.as_str() {
        "subagent" => RunningTaskKind::Subagent,
        "shell" => RunningTaskKind::Shell,
        _ => return Err(ApiError::not_found("unknown task kind")),
    };
    let bridge = state
        .sessions
        .command_bridge(query.session_id.as_deref(), query.instance_id.as_deref())?;
    bridge.cancel_task(&bridge.current_session_id(), kind, &id)?;
    Ok(StatusCode::ACCEPTED)
}

async fn list_shells(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
) -> Result<Json<ShellListResponse>, ApiError> {
    if let Some(session_id) = query
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        ensure_session_id_in_workspace(&state, session_id).await?;
    }
    let resolved_id = state
        .sessions
        .resolve_session_id(query.session_id.as_deref());
    let sessions_dir = state.sessions_dir.clone();
    let id_for_task = resolved_id.clone();
    let mut shells =
        tokio::task::spawn_blocking(move || load_session_shell_views(&sessions_dir, &id_for_task))
            .await
            .map_err(|error| {
                ApiError::internal(format!("shell history read join failed: {error}"))
            })?
            .map_err(map_session_load_error)?;
    if let Ok(bridge) = state.sessions.bridge_for(Some(&resolved_id)) {
        for live in bridge.shells() {
            if let Some(existing) = shells.iter_mut().find(|shell| shell.id == live.id) {
                *existing = live;
            } else {
                shells.push(live);
            }
        }
    }
    Ok(Json(ShellListResponse {
        session_id: resolved_id,
        shells,
    }))
}

async fn interrupt_turn(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(query.session_id.as_deref(), query.instance_id.as_deref())?;
    bridge.interrupt()?;
    Ok(StatusCode::ACCEPTED)
}

async fn respond_permission(
    State(state): State<AppState>,
    AxumPath(request_id): AxumPath<String>,
    Json(payload): Json<PermissionDecisionRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .sessions
        .respond_permission(&request_id, payload.decision)?;
    Ok(StatusCode::OK)
}

async fn respond_question(
    State(state): State<AppState>,
    AxumPath(request_id): AxumPath<String>,
    Json(payload): Json<QuestionAnswerRequest>,
) -> Result<StatusCode, ApiError> {
    match payload {
        QuestionAnswerRequest::Answer { answers } => {
            state
                .sessions
                .respond_question(&request_id, Some(answers), None)?;
        }
        QuestionAnswerRequest::Cancel { reason } => {
            state.sessions.respond_question(&request_id, None, reason)?;
        }
    }
    Ok(StatusCode::OK)
}

#[derive(Debug, Deserialize)]
struct UsageReportQuery {
    utc_offset_minutes: i32,
}

async fn get_usage_report(
    State(state): State<AppState>,
    Query(query): Query<UsageReportQuery>,
) -> Result<Json<crate::event_store::usage_stats::UsageReport>, ApiError> {
    if !(-14 * 60..=14 * 60).contains(&query.utc_offset_minutes) {
        return Err(ApiError::bad_request(
            "utc_offset_minutes must be within ±14 hours",
        ));
    }
    let sessions_dir = state.sessions_dir.clone();
    let workspace = crate::event_store::workspace_root(&state.workspace_dir);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let report = tokio::task::spawn_blocking(move || {
        crate::event_store::usage_stats::usage_report(
            &sessions_dir,
            Some(workspace),
            query.utc_offset_minutes,
            now_ms,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("usage report join failed: {error}")))?
    .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    Ok(Json(report))
}

async fn list_sessions(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
) -> Result<Json<SessionListResponse>, ApiError> {
    let viewer_session_id = state
        .sessions
        .resolve_session_id(query.session_id.as_deref());
    let sessions_dir = state.sessions_dir.clone();
    let workspace_root = crate::event_store::workspace_root(&state.workspace_dir);
    let summaries = tokio::task::spawn_blocking(move || merged_session_summaries(&sessions_dir))
        .await
        .map_err(|error| ApiError::internal(format!("session list join failed: {error}")))?
        .map_err(|error| ApiError::internal(error.to_string()))?;

    let live_statuses = state.sessions.live_statuses();
    let live_summaries = state.sessions.live_session_summaries();
    let mut seen_ids = std::collections::HashSet::new();

    let mut sessions: Vec<SessionSummaryView> = summaries
        .into_iter()
        .filter(|summary| {
            summary
                .workspace
                .as_deref()
                .is_none_or(|ws| ws == workspace_root)
        })
        .map(|summary| {
            seen_ids.insert(summary.session_id.clone());
            let live_path = state
                .sessions_dir
                .join(format!("{}.jsonl", summary.session_id));
            let disk_title = summary
                .title
                .map(|title| crate::redact::restore_session_text(&summary.session_id, &title));
            let live = live_statuses.get(&summary.session_id);
            let title = live.and_then(|status| status.title.clone()).or(disk_title);
            SessionSummaryView {
                id: summary.session_id,
                title,
                model: summary.model,
                workspace_root: summary.workspace,
                updated_at_ms: summary.last_timestamp_ms.map(|ts| ts as u64),
                archived: !live_path.exists(),
                status: live.map(|s| s.status).unwrap_or(SessionRunStatus::Idle),
                pending_permissions_count: live.map(|s| s.pending_permissions_count).unwrap_or(0),
                pending_questions_count: live.map(|s| s.pending_questions_count).unwrap_or(0),
                active: live.is_some(),
                is_empty_draft: false,
            }
        })
        .collect();

    let mut extra_live: Vec<SessionSummaryView> = live_summaries
        .into_iter()
        .filter(|item| !seen_ids.contains(&item.id))
        .filter(|item| !item.is_empty_draft || item.id == viewer_session_id)
        .collect();
    extra_live.sort_by_key(|item| std::cmp::Reverse(item.updated_at_ms));
    extra_live.extend(sessions);
    sessions = extra_live;

    Ok(Json(SessionListResponse { sessions }))
}

async fn create_session(State(state): State<AppState>) -> Result<Response, ApiError> {
    match state.sessions.create_session().await? {
        Some(activated) => Ok((StatusCode::CREATED, Json(activated)).into_response()),
        None => Ok(StatusCode::ACCEPTED.into_response()),
    }
}

async fn resume_session(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Response, ApiError> {
    match state.sessions.open_session(session_id).await? {
        Some(activated) => Ok((StatusCode::OK, Json(activated)).into_response()),
        None => Ok(StatusCode::ACCEPTED.into_response()),
    }
}

async fn rename_session(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath(session_id): AxumPath<String>,
    Json(payload): Json<RenameSessionRequest>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    bridge.rename_session(&session_id, payload.title)?;
    Ok(StatusCode::OK)
}

async fn delete_session(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let session_id = session_id.trim().to_string();
    if session_id.is_empty() {
        return Err(ApiError::bad_request("session_id must not be empty"));
    }
    let removed = state.sessions.prepare_delete_session(&session_id).await?;
    let removed_live = removed.is_some();
    if let Some(removed) = removed {
        removed.bridge.shutdown();
        removed.bridge.join().await;
        if let Some(engine) = removed.engine {
            let _ = engine.join().await;
        }
    }
    let sessions_dir = state.sessions_dir.clone();
    let delete_id = session_id.clone();
    tokio::task::spawn_blocking(move || delete_session_family(&sessions_dir, &delete_id))
        .await
        .map_err(|error| ApiError::internal(format!("session delete join failed: {error}")))?
        .or_else(|error| {
            if removed_live && error.to_string().contains("not found") {
                Ok(0)
            } else {
                Err(error)
            }
        })
        .map_err(|error| {
            let message = error.to_string();
            if message.contains("not found") {
                ApiError::not_found(message)
            } else if message.contains("is busy") {
                ApiError::conflict(message)
            } else {
                ApiError::internal(message)
            }
        })?;
    state.sessions.notify_session_deleted(&session_id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct MessagesQuery {
    before: Option<usize>,
    limit: Option<usize>,
}

async fn get_session_messages(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<SessionMessagesResponse>, ApiError> {
    let resolved_id = state.sessions.resolve_session_id(Some(&session_id));
    let sessions_dir = state.sessions_dir.clone();
    let id_for_task = resolved_id.clone();
    let all_messages = tokio::task::spawn_blocking(move || {
        load_session_history_messages(&sessions_dir, &id_for_task)
    })
    .await
    .map_err(|error| ApiError::internal(format!("history read join failed: {error}")))?
    .map_err(map_session_load_error)?;

    let total = all_messages.len();
    let limit = query
        .limit
        .unwrap_or(DEFAULT_MESSAGES_LIMIT)
        .clamp(1, MAX_MESSAGES_LIMIT);
    let end = query.before.unwrap_or(total).min(total);
    let start = end.saturating_sub(limit);
    let page = all_messages[start..end].to_vec();
    let next_before = (start > 0).then_some(start);

    Ok(Json(SessionMessagesResponse {
        session_id: resolved_id,
        messages: page,
        next_before,
        total,
    }))
}

async fn get_session_children(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<ChildSessionsResponse>, ApiError> {
    let resolved_id = state.sessions.resolve_session_id(Some(&session_id));
    let sessions_dir = state.sessions_dir.clone();
    let id_for_task = resolved_id.clone();
    let mut children = tokio::task::spawn_blocking(move || {
        let direct = sessions_dir.join(format!("{id_for_task}.jsonl"));
        if !direct.is_file() {
            return Ok::<_, anyhow::Error>(Vec::new());
        }
        let members = project_session_members(&sessions_dir, &id_for_task)?;
        Ok(members
            .into_iter()
            .map(|child| {
                let summary = crate::redact::restore_session_text(
                    &id_for_task,
                    &crate::redact::restore_session_text(&child.child_session_id, &child.summary),
                );
                ChildSessionView {
                    child_session_id: child.child_session_id,
                    agent_name: child.agent_name,
                    status: child.status,
                    summary,
                    timestamp_ms: child.timestamp_ms as u64,
                    pool_ordinal: child.pool_ordinal,
                }
            })
            .collect::<Vec<_>>())
    })
    .await
    .map_err(|error| ApiError::internal(format!("children read join failed: {error}")))?
    .map_err(map_session_load_error)?;

    if let Ok(bridge) = state.sessions.bridge_for(Some(&resolved_id)) {
        for live in bridge.live_children() {
            if let Some(existing) = children
                .iter_mut()
                .find(|c| c.child_session_id == live.child_session_id)
            {
                if existing.status.eq_ignore_ascii_case("running") || live.status == "running" {
                    existing.status = live.status;
                }
            } else {
                children.push(live);
            }
        }
    }

    Ok(Json(ChildSessionsResponse {
        session_id: resolved_id,
        children,
    }))
}

async fn get_child_session_messages(
    State(state): State<AppState>,
    AxumPath((session_id, child_id)): AxumPath<(String, String)>,
) -> Result<Json<ChildSessionMessagesResponse>, ApiError> {
    let resolved_parent = state.sessions.resolve_session_id(Some(&session_id));
    let child_id_clean = child_id.trim().to_string();
    if child_id_clean.is_empty()
        || child_id_clean.contains('/')
        || child_id_clean.contains('\\')
        || child_id_clean.contains("..")
    {
        return Err(ApiError::bad_request("invalid child_id"));
    }
    let live_belongs = state
        .sessions
        .bridge_for(Some(&resolved_parent))
        .ok()
        .is_some_and(|bridge| {
            bridge
                .live_children()
                .iter()
                .any(|child| child.child_session_id == child_id_clean)
        });
    let sessions_dir = state.sessions_dir.clone();
    let parent_for_task = resolved_parent.clone();
    let child_for_task = child_id_clean.clone();
    let messages = tokio::task::spawn_blocking(move || {
        if !live_belongs {
            let parent_path = sessions_dir.join(format!("{parent_for_task}.jsonl"));
            let belongs = parent_path.is_file()
                && project_session_members(&sessions_dir, &parent_for_task)?
                    .iter()
                    .any(|child| child.child_session_id == child_for_task);
            if !belongs {
                return Err(anyhow::Error::new(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("child session {child_for_task} not found"),
                )));
            }
        }
        let mut records =
            read_child_session_records_allow_partial_tail(&sessions_dir, &child_for_task)?;
        restore_transcript_records_for_session(&mut records, &child_for_task);
        restore_transcript_records_for_session(&mut records, &parent_for_task);
        Ok::<_, anyhow::Error>(project_history_messages(&records))
    })
    .await
    .map_err(|error| ApiError::internal(format!("child messages join failed: {error}")))?
    .map_err(map_session_load_error)?;

    let active_turn = state
        .sessions
        .bridge_for(Some(&resolved_parent))
        .ok()
        .and_then(|bridge| bridge.child_active_turn(&child_id_clean));
    Ok(Json(ChildSessionMessagesResponse {
        parent_session_id: resolved_parent,
        child_session_id: child_id_clean,
        messages,
        active_turn,
    }))
}

async fn get_session_history(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<SessionHistoryResponse>, ApiError> {
    let session_id = state.sessions.resolve_session_id(Some(&session_id));
    let sessions_dir = state.sessions_dir.clone();
    let history = tokio::task::spawn_blocking(move || {
        let records = load_session_records(&sessions_dir, &session_id)?;
        let entries = project_session_history_tree(&records);
        let current_entry_id = entries
            .iter()
            .find(|entry| entry.is_current)
            .map(|entry| entry.id.clone());
        let entries = entries
            .into_iter()
            .map(|entry| HistoryEntryView {
                navigable: entry.tree_target_id().is_some(),
                details: entry.details,
                id: entry.id,
                parent_id: entry.parent_id,
                sequence: entry.sequence,
                branch_id: entry.branch_id,
                kind: match entry.kind {
                    SessionHistoryEntryKind::User => "user",
                    SessionHistoryEntryKind::Assistant => "assistant",
                    SessionHistoryEntryKind::Other => "other",
                },
                label: entry.label,
            })
            .collect();
        Ok::<_, anyhow::Error>(SessionHistoryResponse {
            session_id,
            entries,
            current_entry_id,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("history read join failed: {error}")))?
    .map_err(map_session_load_error)?;
    Ok(Json(history))
}

fn history_user_message(
    sessions_dir: &Path,
    session_id: &str,
    entry_id: &str,
) -> Result<Option<UserMessageContent>, ApiError> {
    let Some(sequence) = entry_id
        .strip_prefix("entry-")
        .and_then(|id| id.parse::<u64>().ok())
        .filter(|&id| id != 0)
    else {
        return Ok(None);
    };
    let records = load_session_records(sessions_dir, session_id).map_err(map_session_load_error)?;
    let Some(record) = records
        .into_iter()
        .find(|record| record.sequence == sequence)
    else {
        return Ok(None);
    };
    if record.session_id != session_id {
        return Err(ApiError::conflict("the active session has changed"));
    }
    let TranscriptEvent::UserMessage { content } = record.event else {
        return Ok(None);
    };
    Ok(Some(content))
}

fn prepare_history_attachments(
    sessions_dir: &Path,
    session_id: &str,
    entry_id: &str,
) -> Result<Vec<PreparedAttachment>, ApiError> {
    let Some(content) = history_user_message(sessions_dir, session_id, entry_id)? else {
        return Ok(Vec::new());
    };
    if content.attachments.len() > MAX_STORED_ATTACHMENTS {
        return Err(ApiError::bad_request("too many attachments for one draft"));
    }
    content
        .attachments
        .into_iter()
        .map(|attachment| {
            let size_bytes = decode_attachment(&attachment)?.len();
            PreparedAttachment::new(attachment, size_bytes)
        })
        .collect()
}

async fn select_history_entry(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath(session_id): AxumPath<String>,
    Json(payload): Json<SelectHistoryRequest>,
) -> Result<Json<SelectHistoryResponse>, ApiError> {
    if payload.entry_id.trim().is_empty() {
        return Err(ApiError::bad_request("entry_id must not be empty"));
    }
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    let sessions_dir = state.sessions_dir.clone();
    let owner = session_id.clone();
    let entry_id = payload.entry_id;
    let prepared = tokio::task::spawn_blocking(move || {
        prepare_history_attachments(&sessions_dir, &owner, &entry_id)
            .map(|attachments| (entry_id, attachments))
    })
    .await
    .map_err(|error| ApiError::internal(format!("history draft join failed: {error}")))??;
    let (entry_id, attachments) = prepared;
    state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    let content = bridge
        .select_history_entry(session_id.clone(), entry_id)
        .await?;
    state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    let draft = content.map(|mut content| {
        if let Some(redactor) = crate::redact::installed()
            && let Some(values) = crate::redact::session_restore_map(&redactor, Some(&session_id))
        {
            restore_user_message(&values, &mut content);
        }
        HistoryDraft {
            text: content.text,
            selected_skills: content.selected_skills,
            attachments: state.attachments.install(Some(&session_id), attachments),
        }
    });
    Ok(Json(SelectHistoryResponse { session_id, draft }))
}

async fn retry_message(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath((session_id, message_id)): AxumPath<(String, String)>,
    Json(payload): Json<RetryMessageRequest>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    let RetryMessageRequest {
        submission_id,
        text,
    } = payload;
    let submission_id = submission_id.trim().to_owned();
    let key = submission_id.clone();
    Arc::clone(&bridge)
        .submit_once(&key, async move {
            let resolved_id = session_id.clone();
            let sessions_dir = state.sessions_dir.clone();
            let (target_entry_id, content) = tokio::task::spawn_blocking(move || {
                let sequence = parse_history_message_sequence(&message_id)?;
                let records = load_session_records(&sessions_dir, &resolved_id)
                    .map_err(map_session_load_error)?;
                let record = records
                    .iter()
                    .find(|record| record.sequence == sequence)
                    .ok_or_else(|| {
                        ApiError::not_found(format!("message '{message_id}' not found"))
                    })?;
                let TranscriptEvent::UserMessage { content } = &record.event else {
                    return Err(ApiError::bad_request(format!(
                        "message '{message_id}' is not a user message"
                    )));
                };
                if record.session_id != resolved_id {
                    return Err(ApiError::conflict("the active session has changed"));
                }
                let mut content = content.clone();
                if let Some(text) = text
                    && text != content.text
                {
                    let mut parts = std::mem::take(&mut content.parts);
                    parts.retain(|part| matches!(part, UserMessagePart::Attachment { .. }));
                    if !text.is_empty() {
                        parts.insert(0, UserMessagePart::Text { text });
                    }
                    content.replace_parts(parts);
                }
                if content.is_empty() {
                    return Err(ApiError::bad_request(
                        "retried message must include text, attachments or skills",
                    ));
                }
                let entry_id = format!("entry-{sequence}");
                let target_entry_id = project_session_history_tree(&records)
                    .into_iter()
                    .find(|entry| entry.id == entry_id)
                    .and_then(|entry| entry.tree_target_id())
                    .ok_or_else(|| ApiError::conflict("history entry is not navigable"))?;
                Ok::<_, ApiError>((target_entry_id, content))
            })
            .await
            .map_err(|error| {
                ApiError::internal(format!("history retry read join failed: {error}"))
            })??;
            state
                .sessions
                .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
            bridge
                .retry_message(&session_id, target_entry_id, submission_id, content)
                .await
        })
        .await?;
    Ok(StatusCode::ACCEPTED)
}

fn parse_history_message_sequence(message_id: &str) -> Result<u64, ApiError> {
    message_id
        .trim()
        .strip_prefix("seq-")
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ApiError::bad_request(format!("invalid message id '{message_id}'")))
}

async fn navigate_history(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath(session_id): AxumPath<String>,
    Json(payload): Json<NavigateHistoryRequest>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    bridge.navigate_history(&session_id, payload.target_entry_id)?;
    Ok(StatusCode::ACCEPTED)
}

async fn undo_turn(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    bridge.undo()?;
    Ok(StatusCode::ACCEPTED)
}

async fn redo_turn(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    bridge.redo()?;
    Ok(StatusCode::ACCEPTED)
}

async fn compact_session(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let bridge = state
        .sessions
        .command_bridge(Some(&session_id), query.instance_id.as_deref())?;
    bridge.compact()?;
    Ok(StatusCode::ACCEPTED)
}

#[cfg(test)]
async fn update_settings(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Result<StatusCode, ApiError> {
    update_settings_inner(&state, query, payload).await
}

async fn update_worker_settings(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Result<StatusCode, ApiError> {
    if payload.redact_enabled.is_some() || payload.toggle_mcp_server.is_some() {
        return Err(ApiError::bad_request(
            "global settings must be sent through the supervisor",
        ));
    }
    update_settings_inner(&state, query, payload).await
}

async fn update_settings_inner(
    state: &AppState,
    query: SessionQuery,
    mut payload: UpdateSettingsRequest,
) -> Result<StatusCode, ApiError> {
    let target_session = query.session_id.or_else(|| payload.session_id.take());
    let redact_enabled = payload.redact_enabled.take();
    let has_engine_updates = payload.model_id.is_some()
        || payload.reasoning_effort.is_some()
        || payload.permission_mode.is_some()
        || payload.fast_mode.is_some()
        || payload.fake_client.is_some()
        || payload.toggle_mcp_server.is_some();

    if !has_engine_updates && redact_enabled.is_none() {
        return Err(ApiError::bad_request("no settings fields provided"));
    }

    if has_engine_updates {
        let bridge = state
            .sessions
            .command_bridge(target_session.as_deref(), query.instance_id.as_deref())?;
        bridge.update_settings(payload)?;
    }

    if let Some(enabled) = redact_enabled {
        persist_redact_switch(state.config_path.clone(), enabled).await?;
    }

    Ok(StatusCode::ACCEPTED)
}

pub(crate) async fn persist_redact_switch(
    config_path: PathBuf,
    enabled: bool,
) -> Result<(), ApiError> {
    tokio::task::spawn_blocking(move || {
        crate::configuration::persist_redact_switch(&config_path, enabled)
    })
    .await
    .map_err(|error| ApiError::internal(format!("redaction task failed: {error}")))?
    .map_err(|error| ApiError::internal(format!("failed to persist redaction switch: {error:#}")))
}

async fn get_agents(
    State(state): State<AppState>,
) -> Result<Json<AgentsCatalogResponse>, ApiError> {
    agents_catalog_response(&state.config_path).await
}

async fn global_get_agents(
    State(state): State<GlobalState>,
) -> Result<Json<AgentsCatalogResponse>, ApiError> {
    agents_catalog_response(&state.config_path).await
}

fn load_editor_config(
    config_path: &Path,
) -> anyhow::Result<(
    crate::configuration::ConfigDocument,
    crate::configuration::AppConfig,
)> {
    let source = crate::configuration::read_config_document(config_path)?;
    let config = crate::configuration::AppConfig::load_from_str_at_path(config_path, &source.text)?;
    Ok((source, config))
}

async fn agents_catalog_response(
    config_path: &Path,
) -> Result<Json<AgentsCatalogResponse>, ApiError> {
    let config_path = config_path.to_path_buf();
    let catalog = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let (source, config) = load_editor_config(&config_path)?;
        Ok(build_agents_catalog(source.revision, &config))
    })
    .await
    .map_err(|error| ApiError::internal(format!("agents read join failed: {error}")))?
    .map_err(|error| ApiError::internal(format!("failed to load agents config: {error:#}")))?;
    Ok(Json(catalog))
}

fn build_agents_catalog(
    revision: String,
    config: &crate::configuration::AppConfig,
) -> AgentsCatalogResponse {
    let experts = crate::delegation::supported_agent_names()
        .map(|agent_name| {
            let route = config.expert_route_for(agent_name);
            ExpertAgentView {
                agent_name: agent_name.to_string(),
                fallback_to_main: (agent_name == "historian")
                    .then_some(config.agents.historian.fallback_to_main),
                route_id: route
                    .as_ref()
                    .map(|route| route.display_name())
                    .unwrap_or_default(),
                allowed_models: config
                    .agents
                    .allowed_models_for(agent_name)
                    .unwrap_or_default()
                    .iter()
                    .map(crate::configuration::ModelRoute::display_name)
                    .collect(),
                reasoning_effort: config
                    .agents
                    .reasoning_effort_for(agent_name)
                    .map(|effort| effort.as_str().to_string()),
                reasoning_efforts: route
                    .as_ref()
                    .and_then(|route| config.runtime_catalog.route(&route.provider, &route.model))
                    .map(|route| route.generation_defaults.reasoning_efforts.clone())
                    .unwrap_or_default(),
                backend: (agent_name == "reviewer").then(|| {
                    let jev = route
                        .as_ref()
                        .and_then(|route| config.providers.get(&route.provider))
                        .is_some_and(|provider| {
                            provider.reviewer == Some(crate::model::ProviderReviewerBackend::Jev)
                        });
                    if jev { "jev" } else { "chat" }.to_string()
                }),
            }
        })
        .collect();
    AgentsCatalogResponse { revision, experts }
}

async fn global_update_agent_models(
    State(state): State<GlobalState>,
    AxumPath(name): AxumPath<String>,
    Json(payload): Json<UpdateExpertModelsRequest>,
) -> Result<(StatusCode, Json<AgentsCatalogResponse>), ApiError> {
    let _guard = state.config_write.lock().await;
    let config_path = state.config_path.clone();
    let catalog = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let (source, config) = crate::configuration::update_config_document(
            &config_path,
            &payload.revision,
            |mut document| {
                let agent_name = name.trim();
                if !crate::delegation::supported_agent_names()
                    .any(|supported| supported == agent_name)
                {
                    anyhow::bail!("unknown expert agent: {agent_name}");
                }
                let models = payload
                    .model_ids
                    .iter()
                    .map(|id| {
                        crate::configuration::ModelRoute::parse(id)
                            .map(|route| route.display_name())
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                crate::configuration::set_config_scalar(
                    &mut document,
                    &["agents", agent_name, "allowed_models"],
                    crate::configuration::ConfigScalar::Array(models),
                )?;
                Ok(document)
            },
        )?;
        Ok(build_agents_catalog(source.revision, &config))
    })
    .await
    .map_err(|error| ApiError::internal(format!("agents update join failed: {error}")))?
    .map_err(config_update_api_error)?;
    Ok((StatusCode::ACCEPTED, Json(catalog)))
}

#[cfg(test)]
async fn get_config(
    State(state): State<AppState>,
) -> Result<Json<ConfigSnapshotResponse>, ApiError> {
    config_snapshot_response(&state.config_path).await
}

async fn global_get_config(
    State(state): State<GlobalState>,
) -> Result<Json<ConfigSnapshotResponse>, ApiError> {
    config_snapshot_response(&state.config_path).await
}

async fn config_snapshot_response(
    config_path: &Path,
) -> Result<Json<ConfigSnapshotResponse>, ApiError> {
    let config_path = config_path.to_path_buf();
    let snapshot = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let (source, config) = load_editor_config(&config_path)?;
        Ok(build_config_snapshot(source, &config))
    })
    .await
    .map_err(|error| ApiError::internal(format!("config read join failed: {error}")))?
    .map_err(|error| ApiError::internal(format!("failed to load config: {error:#}")))?;
    Ok(Json(snapshot))
}

#[cfg(test)]
async fn update_config(
    State(state): State<AppState>,
    Json(payload): Json<UpdateConfigRequest>,
) -> Result<Json<ConfigSnapshotResponse>, ApiError> {
    config_update_response(&state.config_path, payload).await
}

async fn global_update_config(
    State(state): State<GlobalState>,
    Json(payload): Json<UpdateConfigRequest>,
) -> Result<Json<ConfigSnapshotResponse>, ApiError> {
    let _guard = state.config_write.lock().await;
    config_update_response(&state.config_path, payload).await
}

async fn config_update_response(
    config_path: &Path,
    payload: UpdateConfigRequest,
) -> Result<Json<ConfigSnapshotResponse>, ApiError> {
    let config_path = config_path.to_path_buf();
    let updated = tokio::task::spawn_blocking(move || apply_config_update(&config_path, payload))
        .await
        .map_err(|error| ApiError::internal(format!("config update join failed: {error}")))?
        .map_err(config_update_api_error)?;
    Ok(Json(updated))
}

async fn global_list_provider_models(
    State(state): State<GlobalState>,
    Json(draft): Json<UpsertProviderRequest>,
) -> Result<Json<ProviderModelsResponse>, ApiError> {
    let config_path = state.config_path.clone();
    let provider = tokio::task::spawn_blocking(move || resolve_provider_draft(&config_path, draft))
        .await
        .map_err(|error| ApiError::internal(format!("provider resolve join failed: {error}")))?
        .map_err(config_update_api_error)?;
    let models = crate::model::provider_models::list_provider_models(&provider)
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "provider_models_failed",
                format!("{error:#}"),
            )
        })?;
    Ok(Json(ProviderModelsResponse {
        models: models
            .into_iter()
            .map(|model| RemoteModelView {
                id: model.id,
                display_name: model.display_name,
            })
            .collect(),
    }))
}

fn resolve_provider_draft(
    config_path: &Path,
    mut draft: UpsertProviderRequest,
) -> anyhow::Result<crate::model::ResolvedProvider> {
    const DRAFT_MODEL_ID: &str = "letcode-draft-model";
    let name = draft.name.trim().to_string();
    if draft.default_model.trim().is_empty() {
        draft.default_model = DRAFT_MODEL_ID.to_string();
    }
    let source = crate::configuration::read_config_document(config_path)?;
    let document = edit_config_document(
        source.document,
        ConfigEdits {
            upsert_provider: Some(draft),
            ..ConfigEdits::default()
        },
    )?;
    let mut config =
        crate::configuration::AppConfig::load_from_str_at_path(config_path, &document.to_string())?;
    config
        .runtime_catalog
        .providers
        .remove(&name)
        .ok_or_else(|| anyhow::anyhow!("provider '{name}' did not resolve"))
}

fn config_update_api_error(error: anyhow::Error) -> ApiError {
    use crate::model::RuntimeConfigError;
    let message = format!("{error:#}");
    if error.is::<crate::configuration::ConfigConflict>() {
        return ApiError::conflict(message);
    }
    for cause in error.chain() {
        if let Some(config_error) = cause.downcast_ref::<RuntimeConfigError>() {
            return match config_error {
                RuntimeConfigError::Missing(field) => {
                    ApiError::new(StatusCode::BAD_REQUEST, "config_missing_field", message)
                        .with_details(serde_json::json!({ "field": field }))
                }
                RuntimeConfigError::InvalidValue { field, reason } => {
                    ApiError::new(StatusCode::BAD_REQUEST, "config_invalid_value", message)
                        .with_details(serde_json::json!({ "field": field, "reason": reason }))
                }
                RuntimeConfigError::InvalidBinding {
                    field,
                    code,
                    detail,
                    reason,
                } => ApiError::new(StatusCode::BAD_REQUEST, "config_invalid_binding", message)
                    .with_details(serde_json::json!({
                        "field": field,
                        "failure_code": code,
                        "detail": detail,
                        "reason": reason,
                    })),
                RuntimeConfigError::UnknownProtocol(protocol) => {
                    ApiError::new(StatusCode::BAD_REQUEST, "config_unknown_protocol", message)
                        .with_details(serde_json::json!({ "protocol": protocol }))
                }
                RuntimeConfigError::ReservedHeader(header) => {
                    ApiError::new(StatusCode::BAD_REQUEST, "config_reserved_header", message)
                        .with_details(serde_json::json!({ "header": header }))
                }
            };
        }
    }
    ApiError::bad_request(message)
}

fn subagent_mode_str(mode: crate::configuration::SubagentMode) -> &'static str {
    match mode {
        crate::configuration::SubagentMode::Expert => "expert",
        crate::configuration::SubagentMode::Swarm => "swarm",
    }
}

fn config_entry_kind_str(kind: crate::configuration::ConfigEntryKind) -> &'static str {
    match kind {
        crate::configuration::ConfigEntryKind::Text => "text",
        crate::configuration::ConfigEntryKind::Integer => "integer",
        crate::configuration::ConfigEntryKind::Float => "float",
        crate::configuration::ConfigEntryKind::Bool => "bool",
        crate::configuration::ConfigEntryKind::Array => "array",
        crate::configuration::ConfigEntryKind::ReadOnly => "readonly",
    }
}

fn config_array_edit_value(
    document: &toml_edit::DocumentMut,
    path: &[String],
) -> Option<Option<String>> {
    let mut table: &dyn toml_edit::TableLike = document.as_table();
    for (index, segment) in path.iter().enumerate() {
        let item = table.get(segment)?;
        if index + 1 == path.len() {
            let array = item.as_value().and_then(toml_edit::Value::as_array)?;
            let mut items = Vec::with_capacity(array.len());
            for value in array {
                let text = match value {
                    toml_edit::Value::String(s) => s.value().clone(),
                    toml_edit::Value::Integer(n) => n.value().to_string(),
                    toml_edit::Value::Float(f) => f.value().to_string(),
                    toml_edit::Value::Boolean(b) => b.value().to_string(),
                    _ => return Some(None),
                };
                items.push(text);
            }
            return Some(Some(items.join(", ")));
        }
        table = item.as_table_like()?;
    }
    None
}

fn config_table_string(item: Option<&toml_edit::Item>, key: &str) -> Option<String> {
    item.and_then(|item| item.get(key))
        .and_then(|item| item.as_str())
        .map(str::to_string)
}

fn config_table_integer(item: Option<&toml_edit::Item>, key: &str) -> Option<i64> {
    item.and_then(|item| item.get(key))
        .and_then(|item| item.as_integer())
}

fn config_table_string_array(item: Option<&toml_edit::Item>, key: &str) -> Vec<String> {
    item.and_then(|item| item.get(key))
        .and_then(|item| item.as_array())
        .map(|array| {
            array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy)]
enum AdvancedFieldKind {
    String,
    Integer,
    Float,
    Bool,
    StringArray,
    BoolOrAuto,
    StringMap,
}

struct AdvancedFieldSpec {
    key: &'static str,
    path: &'static [&'static str],
    kind: AdvancedFieldKind,
}

const MODEL_ADVANCED_FIELDS: &[AdvancedFieldSpec] = &[
    AdvancedFieldSpec {
        key: "input_limit",
        path: &["input_limit"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "output_limit",
        path: &["output_limit"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "effective_input_limit_tokens",
        path: &["effective_input_limit_tokens"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "metadata_model",
        path: &["metadata_model"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "capabilities_parallel_tool_calls",
        path: &["capabilities", "parallel_tool_calls"],
        kind: AdvancedFieldKind::BoolOrAuto,
    },
    AdvancedFieldSpec {
        key: "capabilities_service_tier",
        path: &["capabilities", "service_tier"],
        kind: AdvancedFieldKind::BoolOrAuto,
    },
    AdvancedFieldSpec {
        key: "temperature",
        path: &["generation", "temperature"],
        kind: AdvancedFieldKind::Float,
    },
    AdvancedFieldSpec {
        key: "top_p",
        path: &["generation", "top_p"],
        kind: AdvancedFieldKind::Float,
    },
    AdvancedFieldSpec {
        key: "reasoning_summary",
        path: &["generation", "reasoning_summary"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "text_verbosity",
        path: &["generation", "text_verbosity"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "service_tier",
        path: &["generation", "service_tier"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "cache_enabled",
        path: &["cache", "enabled"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "cache_retention",
        path: &["cache", "retention"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "cache_namespace",
        path: &["cache", "namespace"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "transport_websocket",
        path: &["transport", "websocket"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "variant",
        path: &["protocol_settings", "variant"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "anthropic_thinking_mode",
        path: &[
            "protocol_settings",
            "anthropic",
            "anthropic_thinking",
            "mode",
        ],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "anthropic_thinking_budget",
        path: &[
            "protocol_settings",
            "anthropic",
            "anthropic_thinking",
            "budget_tokens",
        ],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "anthropic_version",
        path: &["protocol_settings", "anthropic", "anthropic_version"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "anthropic_betas",
        path: &["protocol_settings", "anthropic", "anthropic_betas"],
        kind: AdvancedFieldKind::StringArray,
    },
    AdvancedFieldSpec {
        key: "responses_store",
        path: &["protocol_settings", "responses", "store"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "responses_include",
        path: &["protocol_settings", "responses", "include"],
        kind: AdvancedFieldKind::StringArray,
    },
    AdvancedFieldSpec {
        key: "responses_async_tools",
        path: &["protocol_settings", "responses", "async_tools"],
        kind: AdvancedFieldKind::StringArray,
    },
    AdvancedFieldSpec {
        key: "completions_include_usage",
        path: &["protocol_settings", "completions", "include_usage"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "completions_max_tokens_field",
        path: &["protocol_settings", "completions", "max_tokens_field"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "completions_developer_role",
        path: &["protocol_settings", "completions", "developer_role"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "qwen_thinking_budget",
        path: &["protocol_settings", "qwen", "thinking_budget"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "qwen_preserve_thinking",
        path: &["protocol_settings", "qwen", "preserve_thinking"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "glm_clear_thinking",
        path: &["protocol_settings", "glm", "clear_thinking"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "google_thinking_budget",
        path: &["protocol_settings", "google", "thinking_budget"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "google_include_thoughts",
        path: &["protocol_settings", "google", "include_thoughts"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "google_cached_content",
        path: &["protocol_settings", "google", "cached_content"],
        kind: AdvancedFieldKind::String,
    },
];

const PROVIDER_ADVANCED_FIELDS: &[AdvancedFieldSpec] = &[
    AdvancedFieldSpec {
        key: "auth_type",
        path: &["auth", "type"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "auth_name",
        path: &["auth", "name"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "connect_timeout_secs",
        path: &["transport", "connect_timeout_secs"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "no_proxy_loopback",
        path: &["transport", "no_proxy_loopback"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "retry_enabled",
        path: &["retry", "enabled"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "retry_max_attempts",
        path: &["retry", "max_attempts"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "retry_max_recovery_attempts",
        path: &["retry", "max_recovery_attempts"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "retry_initial_delay_secs",
        path: &["retry", "initial_delay_secs"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "retry_exponential_backoff",
        path: &["retry", "exponential_backoff"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "retry_backoff_multiplier",
        path: &["retry", "backoff_multiplier"],
        kind: AdvancedFieldKind::Float,
    },
    AdvancedFieldSpec {
        key: "retry_jitter_secs",
        path: &["retry", "jitter_secs"],
        kind: AdvancedFieldKind::Integer,
    },
    AdvancedFieldSpec {
        key: "cache_enabled",
        path: &["cache", "enabled"],
        kind: AdvancedFieldKind::Bool,
    },
    AdvancedFieldSpec {
        key: "cache_retention",
        path: &["cache", "retention"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "cache_namespace",
        path: &["cache", "namespace"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "variant",
        path: &["protocol_settings", "variant"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "endpoint_responses_path",
        path: &["endpoints", "responses", "path"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "endpoint_completions_path",
        path: &["endpoints", "completions", "path"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "endpoint_anthropic_path",
        path: &["endpoints", "anthropic", "path"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "endpoint_google_path",
        path: &["endpoints", "google", "path"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "endpoint_jev_path",
        path: &["endpoints", "jev", "path"],
        kind: AdvancedFieldKind::String,
    },
    AdvancedFieldSpec {
        key: "headers",
        path: &["headers"],
        kind: AdvancedFieldKind::StringMap,
    },
    AdvancedFieldSpec {
        key: "query",
        path: &["query"],
        kind: AdvancedFieldKind::StringMap,
    },
];

struct DefaultConfigEntrySpec {
    path: &'static [&'static str],
    kind: &'static str,
    default_display: &'static str,
}

const DEFAULT_ADVANCED_ENTRIES: &[DefaultConfigEntrySpec] = &[
    DefaultConfigEntrySpec {
        path: &["global", "max_iterations"],
        kind: "integer",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["global", "max_tool_calls"],
        kind: "integer",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["global", "tool_timeout_secs"],
        kind: "integer",
        default_display: "60",
    },
    DefaultConfigEntrySpec {
        path: &["global", "sessions_dir"],
        kind: "text",
        default_display: "sessions",
    },
    DefaultConfigEntrySpec {
        path: &["global", "log_file"],
        kind: "text",
        default_display: "logs/combined.log",
    },
    DefaultConfigEntrySpec {
        path: &["global", "redact"],
        kind: "bool",
        default_display: "true",
    },
    DefaultConfigEntrySpec {
        path: &["global", "submit_while_running"],
        kind: "text",
        default_display: "insert",
    },
    DefaultConfigEntrySpec {
        path: &["global", "compaction", "preserve_recent_tokens"],
        kind: "integer",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "enabled"],
        kind: "bool",
        default_display: "true",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "max_attempts"],
        kind: "integer",
        default_display: "50",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "max_recovery_attempts"],
        kind: "integer",
        default_display: "3",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "initial_delay_secs"],
        kind: "integer",
        default_display: "1",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "exponential_backoff"],
        kind: "bool",
        default_display: "true",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "backoff_multiplier"],
        kind: "float",
        default_display: "2.0",
    },
    DefaultConfigEntrySpec {
        path: &["global", "retry", "jitter_secs"],
        kind: "integer",
        default_display: "1",
    },
    DefaultConfigEntrySpec {
        path: &["global", "session_archive", "enabled"],
        kind: "bool",
        default_display: "true",
    },
    DefaultConfigEntrySpec {
        path: &["global", "session_archive", "older_than_days"],
        kind: "integer",
        default_display: "7",
    },
    DefaultConfigEntrySpec {
        path: &["permissions", "mode"],
        kind: "text",
        default_display: "default",
    },
    DefaultConfigEntrySpec {
        path: &["subagents", "mode"],
        kind: "text",
        default_display: "expert",
    },
    DefaultConfigEntrySpec {
        path: &["subagents", "max_depth"],
        kind: "integer",
        default_display: "3",
    },
    DefaultConfigEntrySpec {
        path: &["subagents", "max_concurrent"],
        kind: "integer",
        default_display: "16",
    },
    DefaultConfigEntrySpec {
        path: &["subagents", "max_pending_messages"],
        kind: "integer",
        default_display: "16",
    },
    DefaultConfigEntrySpec {
        path: &["subagents", "max_message_bytes"],
        kind: "integer",
        default_display: "16384",
    },
    DefaultConfigEntrySpec {
        path: &["subagents", "run_timeout_secs"],
        kind: "integer",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["fake", "clock", "timezone"],
        kind: "text",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["fake", "clock", "date"],
        kind: "text",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["server", "bind"],
        kind: "text",
        default_display: "127.0.0.1:8765",
    },
    DefaultConfigEntrySpec {
        path: &["server", "public_url"],
        kind: "text",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["server", "cors_origins"],
        kind: "array",
        default_display: "",
    },
    DefaultConfigEntrySpec {
        path: &["server", "push_enabled"],
        kind: "bool",
        default_display: "true",
    },
    DefaultConfigEntrySpec {
        path: &["server", "push_idle_delay_secs"],
        kind: "integer",
        default_display: "5",
    },
];

fn lookup_nested_item<'a>(
    root: Option<&'a toml_edit::Item>,
    path: &[&str],
) -> Option<&'a toml_edit::Item> {
    let mut current = root?;
    for segment in path {
        current = current.get(segment)?;
    }
    Some(current)
}

fn read_advanced_fields(
    root: Option<&toml_edit::Item>,
    specs: &[AdvancedFieldSpec],
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for spec in specs {
        let Some(item) = lookup_nested_item(root, spec.path) else {
            continue;
        };
        let value = match spec.kind {
            AdvancedFieldKind::String => item
                .as_str()
                .map(|s| serde_json::Value::String(s.to_string())),
            AdvancedFieldKind::Integer => item.as_integer().map(serde_json::Value::from),
            AdvancedFieldKind::Float => item
                .as_float()
                .or_else(|| item.as_integer().map(|n| n as f64))
                .and_then(serde_json::Number::from_f64)
                .map(serde_json::Value::Number),
            AdvancedFieldKind::Bool => item.as_bool().map(serde_json::Value::Bool),
            AdvancedFieldKind::StringArray => item.as_array().map(|array| {
                serde_json::Value::Array(
                    array
                        .iter()
                        .filter_map(|v| {
                            v.as_str().map(|s| serde_json::Value::String(s.to_string()))
                        })
                        .collect(),
                )
            }),
            AdvancedFieldKind::BoolOrAuto => item.as_value().and_then(|v| match v {
                toml_edit::Value::Boolean(b) => Some(serde_json::Value::Bool(*b.value())),
                toml_edit::Value::String(s) => {
                    Some(serde_json::Value::String(s.value().to_string()))
                }
                _ => None,
            }),
            AdvancedFieldKind::StringMap => item.as_table_like().map(|table| {
                let mut obj = serde_json::Map::new();
                for (k, v) in table.iter() {
                    if let Some(s) = v.as_str() {
                        obj.insert(k.to_string(), serde_json::Value::String(s.to_string()));
                    }
                }
                serde_json::Value::Object(obj)
            }),
        };
        if let Some(value) = value {
            map.insert(spec.key.to_string(), value);
        }
    }
    serde_json::Value::Object(map)
}

fn remove_and_prune_relative(
    document: &mut toml_edit::DocumentMut,
    base: &[&str],
    relative: &[&str],
) -> anyhow::Result<()> {
    let mut full = Vec::with_capacity(base.len() + relative.len());
    full.extend_from_slice(base);
    full.extend_from_slice(relative);
    remove_config_key(document, &full)?;
    for depth in 1..relative.len() {
        prune_empty_config_table(document, &full[..full.len() - depth]);
    }
    Ok(())
}

fn apply_advanced_fields(
    document: &mut toml_edit::DocumentMut,
    base: &[&str],
    specs: &[AdvancedFieldSpec],
    patch: &serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<()> {
    use crate::configuration::{ConfigScalar, set_config_item, set_config_scalar};
    for (key, value) in patch {
        let Some(spec) = specs.iter().find(|spec| spec.key == key.as_str()) else {
            anyhow::bail!("unknown advanced config field: {key}");
        };
        let mut full = Vec::with_capacity(base.len() + spec.path.len());
        full.extend_from_slice(base);
        full.extend_from_slice(spec.path);
        if value.is_null() {
            remove_and_prune_relative(document, base, spec.path)?;
            continue;
        }
        match spec.kind {
            AdvancedFieldKind::String => {
                let text = value
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("{key} must be a string"))?
                    .trim();
                if text.is_empty() {
                    remove_and_prune_relative(document, base, spec.path)?;
                } else {
                    set_config_scalar(document, &full, ConfigScalar::String(text.to_string()))?;
                }
            }
            AdvancedFieldKind::Integer => {
                let n = value
                    .as_i64()
                    .ok_or_else(|| anyhow::anyhow!("{key} must be an integer"))?;
                set_config_scalar(document, &full, ConfigScalar::Integer(n))?;
            }
            AdvancedFieldKind::Float => {
                let f = value
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("{key} must be a number"))?;
                set_config_scalar(document, &full, ConfigScalar::Float(f))?;
            }
            AdvancedFieldKind::Bool => {
                let b = value
                    .as_bool()
                    .ok_or_else(|| anyhow::anyhow!("{key} must be a boolean"))?;
                set_config_scalar(document, &full, ConfigScalar::Bool(b))?;
            }
            AdvancedFieldKind::StringArray => {
                let arr = value
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("{key} must be an array of strings"))?;
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(|item| item.as_str().map(str::trim))
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect();
                if items.is_empty() {
                    remove_and_prune_relative(document, base, spec.path)?;
                } else {
                    set_config_scalar(document, &full, ConfigScalar::Array(items))?;
                }
            }
            AdvancedFieldKind::BoolOrAuto => match value {
                serde_json::Value::Bool(b) => {
                    set_config_scalar(document, &full, ConfigScalar::Bool(*b))?;
                }
                serde_json::Value::String(s) if s.trim().eq_ignore_ascii_case("auto") => {
                    set_config_scalar(document, &full, ConfigScalar::String("auto".to_string()))?;
                }
                _ => anyhow::bail!("{key} must be true, false, or auto"),
            },
            AdvancedFieldKind::StringMap => {
                let obj = value
                    .as_object()
                    .ok_or_else(|| anyhow::anyhow!("{key} must be a key-value map"))?;
                if obj.is_empty() {
                    remove_and_prune_relative(document, base, spec.path)?;
                } else {
                    let mut table = toml_edit::Table::new();
                    for (entry_key, entry_val) in obj {
                        let k = entry_key.trim();
                        let v = entry_val
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("{key}.{k} must be a string"))?
                            .trim();
                        if !k.is_empty() {
                            table.insert(k, toml_edit::value(v));
                        }
                    }
                    if table.is_empty() {
                        remove_and_prune_relative(document, base, spec.path)?;
                    } else {
                        set_config_item(document, &full, toml_edit::Item::Table(table))?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn config_table_raw_value(item: Option<&toml_edit::Item>, key: &str) -> Option<serde_json::Value> {
    item.and_then(|item| item.get(key))
        .and_then(|item| item.as_value())
        .and_then(|value| match value {
            toml_edit::Value::Boolean(flag) => Some(serde_json::Value::Bool(*flag.value())),
            toml_edit::Value::Integer(number) => Some(serde_json::Value::from(*number.value())),
            toml_edit::Value::String(text) => {
                Some(serde_json::Value::String(text.value().to_string()))
            }
            _ => None,
        })
}

fn apply_config_raw_value(
    document: &mut toml_edit::DocumentMut,
    path: &[&str],
    value: Option<Option<serde_json::Value>>,
    allow_number: bool,
    allow_omit: bool,
) -> anyhow::Result<()> {
    match value {
        None => Ok(()),
        Some(None) => remove_config_key(document, path),
        Some(Some(value)) => {
            let scalar = match value {
                serde_json::Value::Bool(flag) => crate::configuration::ConfigScalar::Bool(flag),
                serde_json::Value::Number(number) if allow_number => {
                    let number = number
                        .as_u64()
                        .ok_or_else(|| anyhow::anyhow!("value must be a non-negative integer"))?;
                    crate::configuration::ConfigScalar::Integer(number as i64)
                }
                serde_json::Value::String(text)
                    if text == "auto" || (allow_omit && text == "omit") =>
                {
                    crate::configuration::ConfigScalar::String(text)
                }
                _ => anyhow::bail!("unsupported configuration value"),
            };
            crate::configuration::set_config_scalar(document, path, scalar)
        }
    }
}

fn env_var_present(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
}

fn build_config_snapshot(
    source: crate::configuration::ConfigDocument,
    config: &crate::configuration::AppConfig,
) -> ConfigSnapshotResponse {
    let document = source.document;
    let (active_provider_name, _) = config.active_provider();

    let providers = config
        .providers
        .iter()
        .map(|(name, provider)| {
            let provider_table = document.get("providers").and_then(|item| item.get(name));
            let auth_table = provider_table.and_then(|item| item.get("auth"));
            let models_table = provider_table.and_then(|item| item.get("models"));
            let credential_env = config_table_string(auth_table, "credential_env")
                .or_else(|| config_table_string(provider_table, "api_key_env"));
            let default_credential_env = crate::configuration::provider_api_key_env_var(name);
            let has_stored_credential = config_table_string(auth_table, "credential")
                .or_else(|| config_table_string(provider_table, "api_key"))
                .is_some_and(|value| !value.trim().is_empty());
            let credential_source = if let Some(env_name) = credential_env.as_deref() {
                if env_var_present(env_name) {
                    "environment"
                } else {
                    "none"
                }
            } else if env_var_present(&default_credential_env) {
                "environment"
            } else if has_stored_credential {
                "inline"
            } else {
                "none"
            };
            let models = provider
                .models
                .iter()
                .map(|(id, _model)| {
                    let raw_model = models_table.and_then(|item| item.get(id));
                    let generation = raw_model.and_then(|item| item.get("generation"));
                    let route = config.runtime_catalog.route(name, id);
                    ProviderModelConfigView {
                        id: id.clone(),
                        label: provider.model_label(id),
                        display_name: config_table_string(raw_model, "display"),
                        model_override: config_table_string(raw_model, "model_override"),
                        protocol: config_table_string(raw_model, "protocol"),
                        context_window: config_table_integer(raw_model, "context_window")
                            .and_then(|value| u64::try_from(value).ok()),
                        max_output_tokens: config_table_raw_value(
                            generation,
                            "max_output_tokens",
                        ),
                        reasoning_effort: config_table_string(generation, "reasoning_effort"),
                        reasoning_efforts: config_table_string_array(
                            generation,
                            "reasoning_efforts",
                        ),
                        supports_tools: config_table_raw_value(
                            raw_model.and_then(|item| item.get("capabilities")),
                            "tools",
                        ),
                        supports_reasoning: config_table_raw_value(
                            raw_model.and_then(|item| item.get("capabilities")),
                            "reasoning",
                        ),
                        supports_input_images: config_table_raw_value(
                            raw_model.and_then(|item| item.get("capabilities")),
                            "input_images",
                        ),
                        supports_input_pdf: config_table_raw_value(
                            raw_model.and_then(|item| item.get("capabilities")),
                            "input_pdf",
                        ),
                        parallel_tool_calls: config_table_raw_value(
                            generation,
                            "parallel_tool_calls",
                        )
                        .and_then(|value| value.as_bool()),
                        thinking_display: config_table_string(
                            raw_model
                                .and_then(|item| item.get("protocol_settings"))
                                .and_then(|item| item.get("anthropic"))
                                .and_then(|item| item.get("anthropic_thinking")),
                            "display",
                        ),
                        advanced: read_advanced_fields(raw_model, MODEL_ADVANCED_FIELDS),
                        resolved: route
                            .map(|route| {
                                let fast_modes: Vec<&str> =
                                    crate::model::service_tier::available_fast_modes(route)
                                        .into_iter()
                                        .map(crate::fast_mode::FastModeTier::as_str)
                                        .collect();
                                serde_json::json!({
                                    "fast_modes": fast_modes,
                                    "context_window": route.context_window,
                                    "input_limit": route.input_limit,
                                    "output_limit": route.output_limit,
                                    "max_output_tokens": route.generation_defaults.max_output_tokens,
                                    "reasoning_effort": route.generation_defaults.reasoning_effort,
                                    "reasoning_efforts": route.generation_defaults.reasoning_efforts,
                                    "supports_tools": route.capabilities.tools,
                                    "supports_reasoning": route.capabilities.reasoning,
                                    "supports_input_images": route.capabilities.input_images,
                                    "supports_input_pdf": route.capabilities.input_pdf,
                                    "parallel_tool_calls": route.capabilities.parallel_tool_calls,
                                    "service_tier": route.generation_defaults.service_tier,
                                    "metadata_model": route.metadata_model,
                                    "metadata_sources": route.metadata_sources,
                                })
                            })
                            .unwrap_or_else(|| serde_json::json!({})),
                    }
                })
                .collect();
            ProviderConfigView {
                name: name.clone(),
                protocol: config_table_string(provider_table, "protocol"),
                base_url: provider.base_url.clone(),
                has_credential: !provider.api_key.trim().is_empty(),
                credential_env,
                has_stored_credential,
                credential_source: credential_source.to_string(),
                default_credential_env,
                default_model: provider.default_model.clone(),
                advanced: read_advanced_fields(provider_table, PROVIDER_ADVANCED_FIELDS),
                models,
            }
        })
        .collect();

    let mut entries: Vec<ConfigEntryView> = crate::configuration::config_entries_in(&document)
        .into_iter()
        .filter(|entry| {
            matches!(
                entry.path.first().map(String::as_str),
                Some("global" | "permissions" | "subagents" | "tools" | "fake" | "server")
            )
        })
        .map(|entry| {
            let mut display = entry.display;
            let mut kind = config_entry_kind_str(entry.kind).to_string();
            let mut edit_value = None;
            if entry.kind == crate::configuration::ConfigEntryKind::Array {
                match config_array_edit_value(&document, &entry.path) {
                    Some(Some(joined)) => {
                        if !joined.is_empty() {
                            display = joined.clone();
                        }
                        edit_value = Some(joined);
                    }
                    Some(None) => {
                        kind = "readonly".to_string();
                    }
                    None => {}
                }
            }
            ConfigEntryView {
                path: entry.path,
                section: entry.section,
                label: entry.label,
                display,
                edit_value,
                kind,
                sensitive: entry.sensitive,
                is_default: false,
            }
        })
        .collect();

    let existing_paths: std::collections::HashSet<Vec<String>> =
        entries.iter().map(|entry| entry.path.clone()).collect();
    for spec in DEFAULT_ADVANCED_ENTRIES {
        let path: Vec<String> = spec
            .path
            .iter()
            .map(|segment| (*segment).to_string())
            .collect();
        if existing_paths.contains(&path) {
            continue;
        }
        let section = path.first().cloned().unwrap_or_default();
        let label = path.last().cloned().unwrap_or_default();
        entries.push(ConfigEntryView {
            path,
            section,
            label,
            display: spec.default_display.to_string(),
            edit_value: Some(spec.default_display.to_string()),
            kind: spec.kind.to_string(),
            sensitive: false,
            is_default: true,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));

    ConfigSnapshotResponse {
        revision: source.revision,
        config_path: config.config_path.display().to_string(),
        active_provider: active_provider_name.to_string(),
        subagents_mode: subagent_mode_str(config.subagents.mode).to_string(),
        submit_while_running: match config.global.submit_while_running {
            crate::configuration::SubmitWhileRunning::Insert => "insert",
            crate::configuration::SubmitWhileRunning::Queue => "queue",
        }
        .to_string(),
        providers,
        entries,
    }
}

fn prune_empty_config_table(document: &mut toml_edit::DocumentMut, path: &[&str]) {
    let Some((key, parents)) = path.split_last() else {
        return;
    };
    let mut table: &mut dyn toml_edit::TableLike = document.as_table_mut();
    for &segment in parents {
        let Some(next) = table
            .get_mut(segment)
            .and_then(toml_edit::Item::as_table_like_mut)
        else {
            return;
        };
        table = next;
    }
    if table
        .get(key)
        .and_then(toml_edit::Item::as_table_like)
        .is_some_and(|child| child.is_empty())
    {
        table.remove(key);
    }
}

fn remove_config_key(document: &mut toml_edit::DocumentMut, path: &[&str]) -> anyhow::Result<()> {
    let Some((key, parents)) = path.split_last() else {
        return Ok(());
    };
    let mut table: &mut dyn toml_edit::TableLike = document.as_table_mut();
    for &segment in parents {
        let Some(next) = table
            .get_mut(segment)
            .and_then(toml_edit::Item::as_table_like_mut)
        else {
            return Ok(());
        };
        table = next;
    }
    table.remove(key);
    Ok(())
}

fn agent_references(
    document: &toml_edit::DocumentMut,
    provider: &str,
    model: Option<&str>,
) -> Vec<String> {
    let mut references = Vec::new();
    let Some(agents) = document.get("agents").and_then(|item| item.as_table_like()) else {
        return references;
    };
    let route = model.map(|model| format!("{provider}/{model}"));
    for (agent_name, agent) in agents.iter() {
        let agent_provider = config_table_string(Some(agent), "provider");
        let agent_model = config_table_string(Some(agent), "model");
        if agent_provider.as_deref() == Some(provider)
            && model.is_none_or(|model| agent_model.as_deref() == Some(model))
        {
            references.push(format!("agents.{agent_name}"));
        }
        for allowed in config_table_string_array(Some(agent), "allowed_models") {
            let matches = match route.as_deref() {
                Some(route) => allowed == route,
                None => allowed
                    .split_once('/')
                    .is_some_and(|(route_provider, _)| route_provider == provider),
            };
            if matches {
                references.push(format!("agents.{agent_name}.allowed_models"));
            }
        }
    }
    references.sort();
    references.dedup();
    references
}

fn ensure_agent_references_removed(
    document: &toml_edit::DocumentMut,
    provider: &str,
    model: Option<&str>,
) -> anyhow::Result<()> {
    let references = agent_references(document, provider, model);
    if references.is_empty() {
        return Ok(());
    }
    let target = match model {
        Some(model) => format!("model '{provider}/{model}'"),
        None => format!("provider '{provider}'"),
    };
    anyhow::bail!(
        "{target} is referenced by {}; update or remove those references before deleting it",
        references.join(", ")
    )
}

fn apply_config_update(
    config_path: &Path,
    payload: UpdateConfigRequest,
) -> anyhow::Result<ConfigSnapshotResponse> {
    let (source, config) =
        crate::configuration::update_config_document(config_path, &payload.revision, |document| {
            edit_config_document(document, payload.edits)
        })?;
    Ok(build_config_snapshot(source, &config))
}

fn edit_config_document(
    mut document: toml_edit::DocumentMut,
    payload: ConfigEdits,
) -> anyhow::Result<toml_edit::DocumentMut> {
    use crate::configuration::{ConfigScalar, remove_config_table, set_config_scalar};

    let mut changed = false;

    if let Some(active) = payload.active_provider {
        let trimmed = active.trim();
        if trimmed.is_empty() {
            anyhow::bail!("active_provider must not be empty");
        }
        set_config_scalar(
            &mut document,
            &["active_provider"],
            ConfigScalar::String(trimmed.to_string()),
        )?;
        changed = true;
    }

    if let Some(mode) = payload.subagents_mode {
        let trimmed = mode.trim().to_ascii_lowercase();
        if !matches!(trimmed.as_str(), "expert" | "swarm") {
            anyhow::bail!("subagents_mode must be expert or swarm");
        }
        set_config_scalar(
            &mut document,
            &["subagents", "mode"],
            ConfigScalar::String(trimmed),
        )?;
        changed = true;
    }

    if let Some(mode) = payload.submit_while_running {
        let trimmed = mode.trim().to_ascii_lowercase();
        if !matches!(trimmed.as_str(), "insert" | "queue") {
            anyhow::bail!("submit_while_running must be insert or queue");
        }
        set_config_scalar(
            &mut document,
            &["global", "submit_while_running"],
            ConfigScalar::String(trimmed),
        )?;
        changed = true;
    }

    for entry in payload.set_entry.into_iter().chain(payload.set_entries) {
        if entry.path.is_empty() {
            anyhow::bail!("config entry path must not be empty");
        }
        let path_refs: Vec<&str> = entry.path.iter().map(String::as_str).collect();
        if entry.delete {
            remove_config_key(&mut document, &path_refs)?;
            for depth in 1..path_refs.len() {
                prune_empty_config_table(&mut document, &path_refs[..path_refs.len() - depth]);
            }
        } else {
            let scalar = match entry.kind.as_str() {
                "bool" => ConfigScalar::Bool(entry.value.trim().parse::<bool>()?),
                "integer" => ConfigScalar::Integer(entry.value.trim().parse::<i64>()?),
                "float" => ConfigScalar::Float(entry.value.trim().parse::<f64>()?),
                "array" => ConfigScalar::Array(
                    entry
                        .value
                        .split(',')
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(str::to_string)
                        .collect(),
                ),
                _ => ConfigScalar::String(entry.value),
            };
            set_config_scalar(&mut document, &path_refs, scalar)?;
        }
        changed = true;
    }

    if let Some(prov) = payload.upsert_provider {
        let name = prov.name.trim();
        let base_url = prov.base_url.trim();
        let default_model = prov.default_model.trim();
        if name.is_empty() || base_url.is_empty() || default_model.is_empty() {
            anyhow::bail!("provider name, base_url, and default_model are required");
        }
        let original = document
            .get("providers")
            .and_then(|providers| providers.get(name));
        let new_provider = original.is_none();
        let models = original
            .and_then(|provider| provider.get("models"))
            .and_then(toml_edit::Item::as_table_like);
        let inferred_default_unchanged = config_table_string(original, "model").is_none()
            && models.is_some_and(|models| models.len() == 1 && models.contains_key(default_model));
        match prov.protocol {
            None => {}
            Some(None) => remove_config_key(&mut document, &["providers", name, "protocol"])?,
            Some(Some(protocol)) => {
                let protocol = protocol.trim().to_ascii_lowercase();
                if !matches!(
                    protocol.as_str(),
                    "responses" | "completions" | "anthropic" | "google"
                ) {
                    anyhow::bail!("unsupported protocol: {protocol}");
                }
                set_config_scalar(
                    &mut document,
                    &["providers", name, "protocol"],
                    ConfigScalar::String(protocol),
                )?;
            }
        }
        let has_endpoints = document
            .get("providers")
            .and_then(|item| item.get(name))
            .and_then(|item| item.get("endpoints"))
            .and_then(|item| item.get("base_url"))
            .is_some();
        if has_endpoints {
            set_config_scalar(
                &mut document,
                &["providers", name, "endpoints", "base_url"],
                ConfigScalar::String(base_url.to_string()),
            )?;
            remove_config_key(&mut document, &["providers", name, "base_url"])?;
        } else {
            set_config_scalar(
                &mut document,
                &["providers", name, "base_url"],
                ConfigScalar::String(base_url.to_string()),
            )?;
            remove_config_key(&mut document, &["providers", name, "endpoints", "base_url"])?;
        }
        if !inferred_default_unchanged {
            set_config_scalar(
                &mut document,
                &["providers", name, "model"],
                ConfigScalar::String(default_model.to_string()),
            )?;
        }
        let auth_exists = document
            .get("providers")
            .and_then(|item| item.get(name))
            .and_then(|item| item.get("auth"))
            .is_some();
        if new_provider {
            let protocol = config_table_string(
                document.get("providers").and_then(|item| item.get(name)),
                "protocol",
            );
            let header_name = match protocol.as_deref() {
                Some("anthropic") => Some("x-api-key"),
                Some("google") => Some("x-goog-api-key"),
                _ => None,
            };
            if let Some(header) = header_name {
                set_config_scalar(
                    &mut document,
                    &["providers", name, "auth", "type"],
                    ConfigScalar::String("header".into()),
                )?;
                set_config_scalar(
                    &mut document,
                    &["providers", name, "auth", "name"],
                    ConfigScalar::String(header.to_string()),
                )?;
            }
        }
        let (credential_path, shorthand_credential_path) = if auth_exists {
            (
                vec!["providers", name, "auth", "credential"],
                vec!["providers", name, "api_key"],
            )
        } else {
            (
                vec!["providers", name, "api_key"],
                vec!["providers", name, "auth", "credential"],
            )
        };
        let (credential_env_path, shorthand_credential_env_path) = if auth_exists {
            (
                vec!["providers", name, "auth", "credential_env"],
                vec!["providers", name, "api_key_env"],
            )
        } else {
            (
                vec!["providers", name, "api_key_env"],
                vec!["providers", name, "auth", "credential_env"],
            )
        };
        if let Some(credential_env) = prov.credential_env {
            remove_config_key(&mut document, &shorthand_credential_env_path)?;
            match credential_env {
                None => remove_config_key(&mut document, &credential_env_path)?,
                Some(value) => {
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        anyhow::bail!("credential_env must not be empty");
                    }
                    set_config_scalar(
                        &mut document,
                        &credential_env_path,
                        ConfigScalar::String(trimmed.to_string()),
                    )?;
                }
            }
        }
        if let Some(api_key) = prov.api_key {
            match api_key {
                None => {
                    remove_config_key(&mut document, &shorthand_credential_path)?;
                    remove_config_key(&mut document, &credential_path)?;
                }
                Some(key) if !key.trim().is_empty() => {
                    remove_config_key(&mut document, &shorthand_credential_path)?;
                    set_config_scalar(
                        &mut document,
                        &credential_path,
                        ConfigScalar::String(key.trim().to_string()),
                    )?;
                }
                Some(_) => {}
            }
        }
        let provider = document.get("providers").and_then(|table| table.get(name));
        if let (Some(key), Some(env)) = (
            config_table_string(provider, "api_key"),
            config_table_string(provider, "api_key_env"),
        ) {
            set_config_scalar(
                &mut document,
                &["providers", name, "auth", "credential"],
                ConfigScalar::String(key),
            )?;
            set_config_scalar(
                &mut document,
                &["providers", name, "auth", "credential_env"],
                ConfigScalar::String(env),
            )?;
            remove_config_key(&mut document, &["providers", name, "api_key"])?;
            remove_config_key(&mut document, &["providers", name, "api_key_env"])?;
        }
        if let Some(advanced) = prov.advanced.as_ref() {
            apply_advanced_fields(
                &mut document,
                &["providers", name],
                PROVIDER_ADVANCED_FIELDS,
                advanced,
            )?;
            if advanced
                .get("auth_type")
                .and_then(serde_json::Value::as_str)
                == Some("none")
            {
                remove_config_key(&mut document, &["providers", name, "api_key"])?;
                remove_config_key(&mut document, &["providers", name, "api_key_env"])?;
                remove_config_key(&mut document, &["providers", name, "auth", "credential"])?;
                remove_config_key(
                    &mut document,
                    &["providers", name, "auth", "credential_env"],
                )?;
                remove_config_key(&mut document, &["providers", name, "auth", "name"])?;
            } else if document
                .get("providers")
                .and_then(|item| item.get(name))
                .and_then(|item| item.get("auth"))
                .is_some()
            {
                let provider = document.get("providers").and_then(|table| table.get(name));
                if let Some(key) = config_table_string(provider, "api_key") {
                    set_config_scalar(
                        &mut document,
                        &["providers", name, "auth", "credential"],
                        ConfigScalar::String(key),
                    )?;
                    remove_config_key(&mut document, &["providers", name, "api_key"])?;
                }
                let provider = document.get("providers").and_then(|table| table.get(name));
                if let Some(env) = config_table_string(provider, "api_key_env") {
                    set_config_scalar(
                        &mut document,
                        &["providers", name, "auth", "credential_env"],
                        ConfigScalar::String(env),
                    )?;
                    remove_config_key(&mut document, &["providers", name, "api_key_env"])?;
                }
            }
        }
        let models_table = document
            .get("providers")
            .and_then(|item| item.get(name))
            .and_then(|item| item.get("models"));
        let models_table_exists = models_table.is_some();
        let has_default_model_table = models_table
            .and_then(|item| item.as_table_like())
            .is_some_and(|table| table.contains_key(default_model));
        if models_table_exists && !has_default_model_table {
            crate::configuration::set_config_item(
                &mut document,
                &["providers", name, "models", default_model],
                toml_edit::Item::Table(toml_edit::Table::new()),
            )?;
        }
        let imports: Vec<&str> = prov
            .import_models
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty() && *id != default_model)
            .collect();
        if !imports.is_empty() {
            set_config_scalar(
                &mut document,
                &["providers", name, "model"],
                ConfigScalar::String(default_model.to_string()),
            )?;
            for id in std::iter::once(default_model).chain(imports) {
                let exists = document
                    .get("providers")
                    .and_then(|item| item.get(name))
                    .and_then(|item| item.get("models"))
                    .and_then(|item| item.get(id))
                    .is_some();
                if !exists {
                    crate::configuration::set_config_item(
                        &mut document,
                        &["providers", name, "models", id],
                        toml_edit::Item::Table(toml_edit::Table::new()),
                    )?;
                }
            }
        }
        changed = true;
    }

    if let Some(provider_name) = payload.delete_provider {
        let name = provider_name.trim();
        if name.is_empty() {
            anyhow::bail!("provider name must not be empty");
        }
        ensure_agent_references_removed(&document, name, None)?;
        remove_config_table(&mut document, &["providers", name])?;
        changed = true;
    }

    if let Some(model) = payload.upsert_model {
        let provider = model.provider.trim();
        let model_id = model.model_id.trim();
        if provider.is_empty() || model_id.is_empty() {
            anyhow::bail!("provider and model_id are required");
        }
        let provider_table = document
            .get("providers")
            .and_then(|item| item.get(provider));
        let model_keys: Vec<String> = provider_table
            .and_then(|item| item.get("models"))
            .and_then(|item| item.as_table_like())
            .map(|table| table.iter().map(|(key, _)| key.to_string()).collect())
            .unwrap_or_default();
        if !model_keys.iter().any(|key| key == model_id) {
            let explicit_default = config_table_string(provider_table, "model");
            match explicit_default.as_deref() {
                Some(default)
                    if default != model_id && !model_keys.iter().any(|key| key == default) =>
                {
                    crate::configuration::set_config_item(
                        &mut document,
                        &["providers", provider, "models", default],
                        toml_edit::Item::Table(toml_edit::Table::new()),
                    )?;
                }
                None if !model.set_default
                    && model_keys.len() == 1
                    && model_keys[0] != model_id =>
                {
                    set_config_scalar(
                        &mut document,
                        &["providers", provider, "model"],
                        ConfigScalar::String(model_keys[0].clone()),
                    )?;
                }
                _ => {}
            }
            crate::configuration::set_config_item(
                &mut document,
                &["providers", provider, "models", model_id],
                toml_edit::Item::Table(toml_edit::Table::new()),
            )?;
        }
        let context_window_path = ["providers", provider, "models", model_id, "context_window"];
        let max_output_tokens_path = [
            "providers",
            provider,
            "models",
            model_id,
            "generation",
            "max_output_tokens",
        ];
        let reasoning_effort_path = [
            "providers",
            provider,
            "models",
            model_id,
            "generation",
            "reasoning_effort",
        ];
        let reasoning_efforts_path = [
            "providers",
            provider,
            "models",
            model_id,
            "generation",
            "reasoning_efforts",
        ];
        match model.display_name {
            None => {}
            Some(None) => remove_config_key(
                &mut document,
                &["providers", provider, "models", model_id, "display"],
            )?,
            Some(Some(value)) if !value.trim().is_empty() => {
                set_config_scalar(
                    &mut document,
                    &["providers", provider, "models", model_id, "display"],
                    ConfigScalar::String(value.trim().to_string()),
                )?;
            }
            Some(Some(_)) => {}
        }
        let model_override_path = ["providers", provider, "models", model_id, "model_override"];
        match model.model_override {
            None => {}
            Some(None) => remove_config_key(&mut document, &model_override_path)?,
            Some(Some(value)) if !value.trim().is_empty() => {
                set_config_scalar(
                    &mut document,
                    &model_override_path,
                    ConfigScalar::String(value.trim().to_string()),
                )?;
            }
            Some(Some(_)) => remove_config_key(&mut document, &model_override_path)?,
        }
        match model.protocol {
            None => {}
            Some(None) => remove_config_key(
                &mut document,
                &["providers", provider, "models", model_id, "protocol"],
            )?,
            Some(Some(value)) => {
                let trimmed = value.trim().to_ascii_lowercase();
                if !matches!(
                    trimmed.as_str(),
                    "responses" | "completions" | "anthropic" | "google"
                ) {
                    anyhow::bail!("unsupported protocol: {trimmed}");
                }
                set_config_scalar(
                    &mut document,
                    &["providers", provider, "models", model_id, "protocol"],
                    ConfigScalar::String(trimmed),
                )?;
            }
        }
        match model.context_window {
            None => {}
            Some(None) => remove_config_key(&mut document, &context_window_path)?,
            Some(Some(value)) => set_config_scalar(
                &mut document,
                &context_window_path,
                ConfigScalar::Integer(value as i64),
            )?,
        }
        apply_config_raw_value(
            &mut document,
            &max_output_tokens_path,
            model.max_output_tokens,
            true,
            true,
        )?;
        match model.reasoning_effort {
            None => {}
            Some(None) => remove_config_key(&mut document, &reasoning_effort_path)?,
            Some(Some(value)) if !value.trim().is_empty() => {
                set_config_scalar(
                    &mut document,
                    &reasoning_effort_path,
                    ConfigScalar::String(value.trim().to_string()),
                )?;
            }
            Some(Some(_)) => {}
        }
        match model.reasoning_efforts {
            None => {}
            Some(None) => remove_config_key(&mut document, &reasoning_efforts_path)?,
            Some(Some(values)) => {
                let values: Vec<String> = values
                    .iter()
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
                    .collect();
                set_config_scalar(
                    &mut document,
                    &reasoning_efforts_path,
                    ConfigScalar::Array(values),
                )?;
            }
        }
        apply_config_raw_value(
            &mut document,
            &[
                "providers",
                provider,
                "models",
                model_id,
                "capabilities",
                "tools",
            ],
            model.supports_tools,
            false,
            false,
        )?;
        apply_config_raw_value(
            &mut document,
            &[
                "providers",
                provider,
                "models",
                model_id,
                "capabilities",
                "reasoning",
            ],
            model.supports_reasoning,
            false,
            false,
        )?;
        apply_config_raw_value(
            &mut document,
            &[
                "providers",
                provider,
                "models",
                model_id,
                "capabilities",
                "input_images",
            ],
            model.supports_input_images,
            false,
            false,
        )?;
        apply_config_raw_value(
            &mut document,
            &[
                "providers",
                provider,
                "models",
                model_id,
                "capabilities",
                "input_pdf",
            ],
            model.supports_input_pdf,
            false,
            false,
        )?;
        if let Some(choice) = model.parallel_tool_calls {
            let path = [
                "providers",
                provider,
                "models",
                model_id,
                "generation",
                "parallel_tool_calls",
            ];
            match choice {
                Some(value) => set_config_scalar(&mut document, &path, ConfigScalar::Bool(value))?,
                None => remove_config_key(&mut document, &path)?,
            }
        }
        if let Some(choice) = model.thinking_display {
            let path = [
                "providers",
                provider,
                "models",
                model_id,
                "protocol_settings",
                "anthropic",
                "anthropic_thinking",
                "display",
            ];
            match choice.map(|value| value.trim().to_string()) {
                Some(value) if !value.is_empty() => {
                    set_config_scalar(&mut document, &path, ConfigScalar::String(value))?
                }
                _ => {
                    remove_config_key(&mut document, &path)?;
                    prune_empty_config_table(&mut document, &path[..path.len() - 1]);
                    prune_empty_config_table(&mut document, &path[..path.len() - 2]);
                    prune_empty_config_table(&mut document, &path[..path.len() - 3]);
                }
            }
        }
        if let Some(advanced) = model.advanced.as_ref() {
            apply_advanced_fields(
                &mut document,
                &["providers", provider, "models", model_id],
                MODEL_ADVANCED_FIELDS,
                advanced,
            )?;
        }
        if model.set_default {
            set_config_scalar(
                &mut document,
                &["providers", provider, "model"],
                ConfigScalar::String(model_id.to_string()),
            )?;
        }
        changed = true;
    }

    if let Some(del) = payload.delete_model {
        let provider = del.provider.trim();
        let model_id = del.model_id.trim();
        if provider.is_empty() || model_id.is_empty() {
            anyhow::bail!("provider and model_id are required");
        }
        ensure_agent_references_removed(&document, provider, Some(model_id))?;
        remove_config_table(&mut document, &["providers", provider, "models", model_id])?;
        let provider_table = document
            .get("providers")
            .and_then(|item| item.get(provider));
        let remaining: Vec<String> = provider_table
            .and_then(|item| item.get("models"))
            .and_then(|item| item.as_table_like())
            .map(|table| table.iter().map(|(key, _)| key.to_string()).collect())
            .unwrap_or_default();
        let default_model = config_table_string(provider_table, "model");
        if default_model.as_deref() == Some(model_id) {
            match remaining.as_slice() {
                [] => anyhow::bail!("cannot delete the only model of provider '{provider}'"),
                [_] => remove_config_key(&mut document, &["providers", provider, "model"])?,
                _ => anyhow::bail!(
                    "cannot delete default model '{model_id}' while other models remain; set another model as the default first"
                ),
            }
        } else if remaining.is_empty() && default_model.is_none() {
            anyhow::bail!("cannot delete the only model of provider '{provider}'");
        }
        changed = true;
    }

    if !changed {
        anyhow::bail!("no configuration updates provided");
    }
    Ok(document)
}

#[cfg(test)]
async fn get_vapid_public_key(State(state): State<AppState>) -> Json<VapidPublicKeyResponse> {
    vapid_public_key_response(&state.push)
}

async fn global_get_vapid_public_key(
    State(state): State<GlobalState>,
) -> Json<VapidPublicKeyResponse> {
    vapid_public_key_response(&state.push)
}

fn vapid_public_key_response(push: &PushManager) -> Json<VapidPublicKeyResponse> {
    Json(VapidPublicKeyResponse {
        enabled: push.enabled(),
        public_key: push.public_key(),
    })
}

#[cfg(test)]
async fn subscribe_push(
    State(state): State<AppState>,
    Json(payload): Json<PushSubscriptionRequest>,
) -> Result<StatusCode, ApiError> {
    subscribe_push_inner(&state.push, payload)
}

async fn global_subscribe_push(
    State(state): State<GlobalState>,
    Json(payload): Json<PushSubscriptionRequest>,
) -> Result<StatusCode, ApiError> {
    subscribe_push_inner(&state.push, payload)
}

fn subscribe_push_inner(
    push: &PushManager,
    payload: PushSubscriptionRequest,
) -> Result<StatusCode, ApiError> {
    push.subscribe(payload.endpoint, payload.keys.p256dh, payload.keys.auth)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    Ok(StatusCode::CREATED)
}

#[cfg(test)]
async fn unsubscribe_push(
    State(state): State<AppState>,
    Json(payload): Json<PushUnsubscribeRequest>,
) -> Result<StatusCode, ApiError> {
    unsubscribe_push_inner(&state.push, payload)
}

async fn global_unsubscribe_push(
    State(state): State<GlobalState>,
    Json(payload): Json<PushUnsubscribeRequest>,
) -> Result<StatusCode, ApiError> {
    unsubscribe_push_inner(&state.push, payload)
}

fn unsubscribe_push_inner(
    push: &PushManager,
    payload: PushUnsubscribeRequest,
) -> Result<StatusCode, ApiError> {
    push.unsubscribe(&payload.endpoint)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

fn load_session_history_messages(
    sessions_dir: &Path,
    session_id: &str,
) -> anyhow::Result<Vec<HistoryMessageView>> {
    let records = load_session_records(sessions_dir, session_id)?;
    let selected = selected_source_records(
        &records,
        SessionContextCursor {
            branch_id: None,
            leaf_sequence: None,
        },
    )?;
    Ok(project_history_messages(&selected))
}

fn load_session_shell_views(
    sessions_dir: &Path,
    session_id: &str,
) -> anyhow::Result<Vec<ShellView>> {
    let records = load_session_records(sessions_dir, session_id)?;
    let selected = selected_source_records(
        &records,
        SessionContextCursor {
            branch_id: None,
            leaf_sequence: None,
        },
    )?;
    Ok(project_shell_views(&selected))
}

pub(crate) fn project_shell_views(records: &[TranscriptRecord]) -> Vec<ShellView> {
    let mut shells: Vec<ShellView> = Vec::new();
    let mut indices: HashMap<String, usize> = HashMap::new();
    for record in records {
        match &record.event {
            TranscriptEvent::UserShellStarted { id, command } => {
                let view =
                    started_shell_view(id, command, &record.session_id, record.sequence, None);
                if let Some(&index) = indices.get(id) {
                    shells[index] = view;
                } else {
                    indices.insert(id.clone(), shells.len());
                    shells.push(view);
                }
            }
            TranscriptEvent::UserShellFinished {
                id,
                command,
                result,
            } => {
                let sequence = indices
                    .get(id)
                    .and_then(|&index| shells[index].sequence)
                    .unwrap_or(record.sequence);
                let view =
                    shell_view_from_result(id, command, result, &record.session_id, sequence);
                if let Some(&index) = indices.get(id) {
                    shells[index] = view;
                } else {
                    indices.insert(id.clone(), shells.len());
                    shells.push(view);
                }
            }
            _ => {}
        }
    }
    for shell in &mut shells {
        if shell.status == ShellStatus::Running {
            shell.status = ShellStatus::Error;
            shell.error = Some("interrupted: shell completion was not recorded".to_string());
        }
    }
    shells
}

pub(super) fn started_shell_view(
    id: &str,
    command: &str,
    session_id: &str,
    sequence: u64,
    event_seq: Option<u64>,
) -> ShellView {
    ShellView {
        id: id.to_owned(),
        session_id: session_id.to_owned(),
        command: command.to_owned(),
        sequence: Some(sequence),
        event_seq,
        status: ShellStatus::Running,
        stdout: String::new(),
        stderr: String::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        exit_code: None,
        cancelled: false,
        error: None,
    }
}

fn shell_view_from_result(
    id: &str,
    command: &str,
    result: &std::result::Result<crate::tool::command::ShellResult, String>,
    session_id: &str,
    sequence: u64,
) -> ShellView {
    match result {
        Ok(shell) => ShellView {
            id: id.to_string(),
            session_id: session_id.to_string(),
            command: command.to_string(),
            sequence: Some(sequence),
            event_seq: None,
            status: if shell.cancelled {
                ShellStatus::Cancelled
            } else {
                ShellStatus::Finished
            },
            stdout: shell.stdout.text.clone(),
            stderr: shell.stderr.text.clone(),
            stdout_truncated: shell.stdout.truncated,
            stderr_truncated: shell.stderr.truncated,
            exit_code: shell.exit_code,
            cancelled: shell.cancelled,
            error: None,
        },
        Err(message) => ShellView {
            id: id.to_string(),
            session_id: session_id.to_string(),
            command: command.to_string(),
            sequence: Some(sequence),
            event_seq: None,
            status: ShellStatus::Error,
            stdout: String::new(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            exit_code: None,
            cancelled: false,
            error: Some(message.clone()),
        },
    }
}

fn map_session_load_error(error: anyhow::Error) -> ApiError {
    if let Some(resolve_err) = error.downcast_ref::<ResolveSessionError>() {
        return match resolve_err {
            ResolveSessionError::NotFound { .. } => ApiError::not_found(resolve_err.to_string()),
            ResolveSessionError::EmptyQuery | ResolveSessionError::Ambiguous { .. } => {
                ApiError::bad_request(resolve_err.to_string())
            }
            ResolveSessionError::ListFailed(_) => ApiError::internal(resolve_err.to_string()),
        };
    }
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    }) {
        return ApiError::not_found(error.to_string());
    }
    ApiError::internal(error.to_string())
}

fn decode_attachment(attachment: &UserAttachment) -> Result<Vec<u8>, ApiError> {
    let prefix = format!("data:{};base64,", attachment.mime);
    let encoded = attachment
        .data_url
        .strip_prefix(&prefix)
        .ok_or_else(|| ApiError::internal("attachment data URL is invalid"))?;
    STANDARD
        .decode(encoded)
        .map_err(|error| ApiError::internal(error.to_string()))
}

async fn get_session_attachment(
    State(state): State<AppState>,
    AxumPath((session_id, attachment_id)): AxumPath<(String, String)>,
) -> Result<Response, ApiError> {
    let resolved_id = state.sessions.resolve_session_id(Some(&session_id));
    let sessions_dir = state.sessions_dir.clone();
    let attachment = tokio::task::spawn_blocking(move || {
        let records = load_session_records(&sessions_dir, &resolved_id)?;
        for record in records {
            if let TranscriptEvent::UserMessage { content } = record.event
                && let Some(attachment) = content
                    .attachments
                    .into_iter()
                    .find(|attachment| attachment.id == attachment_id)
            {
                return Ok::<_, anyhow::Error>(attachment);
            }
        }
        anyhow::bail!("attachment not found")
    })
    .await
    .map_err(|error| ApiError::internal(format!("attachment read join failed: {error}")))?
    .map_err(|error| {
        let message = error.to_string();
        if message.contains("not found") {
            ApiError::not_found(message)
        } else {
            ApiError::internal(message)
        }
    })?;

    let bytes = decode_attachment(&attachment)?;
    let content_type = HeaderValue::from_str(&attachment.mime)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    if attachment
        .mime
        .split(';')
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/svg+xml"))
    {
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment"),
        );
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok((headers, bytes).into_response())
}

fn load_session_records(
    sessions_dir: &Path,
    session_id: &str,
) -> anyhow::Result<Vec<TranscriptRecord>> {
    let direct = sessions_dir.join(format!("{session_id}.jsonl"));
    let path = if direct.is_file() {
        direct
    } else {
        let resolved = resolve_session_prefix(sessions_dir, session_id)?;
        sessions_dir.join(format!("{resolved}.jsonl"))
    };
    let mut records = read_records(&path)?;
    restore_transcript_records(&mut records);
    Ok(records)
}

pub(super) fn restore_transcript_records(records: &mut [TranscriptRecord]) {
    let Some(session_id) = records.first().map(|record| record.session_id.clone()) else {
        return;
    };
    restore_transcript_records_for_session(records, &session_id);
}

fn restore_transcript_records_for_session(records: &mut [TranscriptRecord], session_id: &str) {
    let Some(redactor) = crate::redact::installed() else {
        return;
    };
    let values = crate::redact::session_restore_map(&redactor, Some(session_id));
    for record in records {
        if let TranscriptEvent::SubagentResult {
            child_session_id, ..
        } = &record.event
            && let Some(child_values) =
                crate::redact::session_restore_map(&redactor, Some(child_session_id))
        {
            restore_transcript_event(&child_values, &mut record.event);
        }
        if let Some(values) = &values {
            restore_transcript_event(values, &mut record.event);
        }
    }
}

fn restore_user_message(values: &crate::redact::RestoreMap, content: &mut UserMessageContent) {
    let mut parts = std::mem::take(&mut content.parts);
    for part in &mut parts {
        if let UserMessagePart::Text { text } = part {
            *text = crate::redact::restore_text(values, text);
        }
    }
    content.replace_parts(parts);
}

fn restore_transcript_event(values: &crate::redact::RestoreMap, event: &mut TranscriptEvent) {
    use crate::redact::{restore_text, restore_value};

    match event {
        TranscriptEvent::UserMessage { content } => restore_user_message(values, content),
        TranscriptEvent::AssistantMessage { content } => {
            *content = restore_text(values, content);
        }
        TranscriptEvent::ReasoningMessage { content, .. } => {
            *content = restore_text(values, content);
        }
        TranscriptEvent::ContextCompaction(compaction) => {
            compaction.summary = restore_text(values, &compaction.summary);
        }
        TranscriptEvent::UserShellStarted { command, .. } => {
            *command = restore_text(values, command);
        }
        TranscriptEvent::UserShellFinished {
            command, result, ..
        } => {
            *command = restore_text(values, command);
            match result {
                Ok(result) => {
                    result.stdout.text = restore_text(values, &result.stdout.text);
                    result.stderr.text = restore_text(values, &result.stderr.text);
                }
                Err(error) => *error = restore_text(values, error),
            }
        }
        TranscriptEvent::ToolCallStarted { args, .. } => {
            restore_value(values, args);
        }
        TranscriptEvent::ToolCallFinished { output, .. } => {
            if let Some(data) = output.data.as_mut() {
                restore_value(values, data);
            }
            if let Some(error) = output.error.as_mut() {
                error.message = restore_text(values, &error.message);
            }
        }
        TranscriptEvent::AssistantTurn(turn) => {
            for part in &mut turn.parts {
                match part {
                    crate::protocol_frames::AssistantPart::MessageBoundary { .. } => {}
                    crate::protocol_frames::AssistantPart::Text { text } => {
                        *text = restore_text(values, text);
                    }
                    crate::protocol_frames::AssistantPart::Reasoning { text, .. } => {
                        *text = restore_text(values, text);
                    }
                    crate::protocol_frames::AssistantPart::ToolCall(call) => {
                        call.arguments_json = restore_text(values, &call.arguments_json);
                    }
                }
            }
        }
        TranscriptEvent::AssistantToolCallBatch {
            text,
            reasoning_content,
            calls,
            ..
        } => {
            if let Some(text) = text.as_mut() {
                *text = restore_text(values, text);
            }
            if let Some(reasoning) = reasoning_content.as_mut() {
                *reasoning = restore_text(values, reasoning);
            }
            for call in calls {
                call.arguments_json = restore_text(values, &call.arguments_json);
            }
        }
        TranscriptEvent::SubagentResult {
            summary,
            structured_result,
            ..
        } => {
            *summary = restore_text(values, summary);
            if let Some(structured) = structured_result {
                structured.summary = restore_text(values, &structured.summary);
                for item in structured
                    .findings
                    .iter_mut()
                    .chain(structured.files_read.iter_mut())
                    .chain(structured.files_changed.iter_mut())
                    .chain(structured.commands_run.iter_mut())
                    .chain(structured.validation.iter_mut())
                    .chain(structured.blockers.iter_mut())
                    .chain(structured.next_steps.iter_mut())
                {
                    *item = restore_text(values, item);
                }
                if let Some(raw) = structured.raw_excerpt.as_mut() {
                    *raw = restore_text(values, raw);
                }
            }
        }
        TranscriptEvent::SessionTitle { title } => {
            *title = restore_text(values, title);
        }
        TranscriptEvent::TodoSnapshot { items } => {
            for item in items {
                item.content = restore_text(values, &item.content);
            }
        }
        _ => {}
    }
}

pub(crate) fn project_history_messages(records: &[TranscriptRecord]) -> Vec<HistoryMessageView> {
    let mut messages: Vec<HistoryMessageView> = Vec::new();
    let mut tool_index: HashMap<String, (usize, usize)> = HashMap::new();
    let mut pending_reasoning: Option<String> = None;

    for record in records {
        match &record.event {
            TranscriptEvent::UserMessage { content } => {
                pending_reasoning = None;
                let attachments = content
                    .attachments
                    .iter()
                    .map(|att| HistoryAttachmentView {
                        id: att.id.clone(),
                        label: att.label.clone(),
                        mime: att.mime.clone(),
                    })
                    .collect();
                messages.push(HistoryMessageView {
                    sequence: record.sequence,
                    id: format!("seq-{}", record.sequence),
                    role: "user".to_string(),
                    selected_skills: content.selected_skills.clone(),
                    text: content.text.clone(),
                    reasoning: None,
                    attachments,
                    tools: Vec::new(),
                    subagent_result: None,
                });
            }
            TranscriptEvent::ReasoningMessage { content, .. } if content.is_empty() => {}
            TranscriptEvent::ReasoningMessage { content, .. } => match &mut pending_reasoning {
                Some(buf) => {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(content);
                }
                None => pending_reasoning = Some(content.clone()),
            },
            TranscriptEvent::AssistantTurn(turn) => {
                let fallback_reasoning = pending_reasoning.take();
                let reasoning_text = turn.display_reasoning();
                let reasoning = (!reasoning_text.is_empty())
                    .then_some(reasoning_text)
                    .or(fallback_reasoning);
                let text = turn.display_text().unwrap_or_default();
                let mut tools = Vec::new();
                let msg_idx = messages.len();
                for call in turn.calls() {
                    let tool_idx = tools.len();
                    tool_index.insert(call.call_id.clone(), (msg_idx, tool_idx));
                    tools.push(HistoryToolView {
                        call_id: call.call_id.clone(),
                        name: call.name.clone(),
                        summary: call.name.clone(),
                        arguments: Some(call.arguments_json.clone()),
                        status: "pending".to_string(),
                        output: None,
                    });
                }
                if !text.is_empty() || reasoning.is_some() || !tools.is_empty() {
                    messages.push(HistoryMessageView {
                        sequence: record.sequence,
                        id: format!("seq-{}", record.sequence),
                        role: "assistant".to_string(),
                        selected_skills: Vec::new(),
                        text,
                        reasoning,
                        attachments: Vec::new(),
                        tools,
                        subagent_result: None,
                    });
                }
            }
            TranscriptEvent::AssistantMessage { content } => {
                let reasoning = pending_reasoning.take();
                messages.push(HistoryMessageView {
                    sequence: record.sequence,
                    id: format!("seq-{}", record.sequence),
                    role: "assistant".to_string(),
                    selected_skills: Vec::new(),
                    text: content.clone(),
                    reasoning,
                    attachments: Vec::new(),
                    tools: Vec::new(),
                    subagent_result: None,
                });
            }
            TranscriptEvent::AssistantToolCallBatch {
                text,
                reasoning_content,
                calls,
                ..
            } => {
                let fallback_reasoning = pending_reasoning.take();
                let reasoning = reasoning_content.clone().or(fallback_reasoning);
                let msg_idx = messages.len();
                let mut tools = Vec::new();
                for call in calls {
                    let tool_idx = tools.len();
                    tool_index.insert(call.call_id.clone(), (msg_idx, tool_idx));
                    tools.push(HistoryToolView {
                        call_id: call.call_id.clone(),
                        name: call.name.clone(),
                        summary: call.name.clone(),
                        arguments: Some(call.arguments_json.clone()),
                        status: "pending".to_string(),
                        output: None,
                    });
                }
                messages.push(HistoryMessageView {
                    sequence: record.sequence,
                    id: format!("seq-{}", record.sequence),
                    role: "assistant".to_string(),
                    selected_skills: Vec::new(),
                    text: text.clone().unwrap_or_default(),
                    reasoning,
                    attachments: Vec::new(),
                    tools,
                    subagent_result: None,
                });
            }
            TranscriptEvent::ToolCallStarted {
                call_id,
                name,
                args,
            } => {
                let args_str = serde_json::to_string(args).ok();
                if let Some(&(msg_idx, tool_idx)) = tool_index.get(call_id)
                    && let Some(tool) = messages
                        .get_mut(msg_idx)
                        .and_then(|m| m.tools.get_mut(tool_idx))
                {
                    tool.status = "running".to_string();
                    if tool.arguments.is_none() {
                        tool.arguments = args_str;
                    }
                } else {
                    let msg_idx = messages.len();
                    tool_index.insert(call_id.clone(), (msg_idx, 0));
                    messages.push(HistoryMessageView {
                        sequence: record.sequence,
                        id: format!("seq-{}", record.sequence),
                        role: "assistant".to_string(),
                        selected_skills: Vec::new(),
                        text: String::new(),
                        reasoning: pending_reasoning.take(),
                        attachments: Vec::new(),
                        tools: vec![HistoryToolView {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            summary: name.clone(),
                            arguments: args_str,
                            status: "running".to_string(),
                            output: None,
                        }],
                        subagent_result: None,
                    });
                }
            }
            TranscriptEvent::ToolCallFinished {
                call_id,
                ok,
                output,
                ..
            } => {
                if let Some(&(msg_idx, tool_idx)) = tool_index.get(call_id)
                    && let Some(tool) = messages
                        .get_mut(msg_idx)
                        .and_then(|m| m.tools.get_mut(tool_idx))
                {
                    tool.status = if *ok { "success" } else { "failure" }.to_string();
                    tool.output = serde_json::to_string_pretty(output).ok();
                }
            }
            TranscriptEvent::ToolCallCancelled { call_id, .. } => {
                if let Some(&(msg_idx, tool_idx)) = tool_index.get(call_id)
                    && let Some(tool) = messages
                        .get_mut(msg_idx)
                        .and_then(|m| m.tools.get_mut(tool_idx))
                {
                    tool.status = "cancelled".to_string();
                }
            }
            TranscriptEvent::ContextCompaction(compaction) => {
                pending_reasoning = None;
                messages.push(HistoryMessageView {
                    sequence: record.sequence,
                    id: format!("seq-{}", record.sequence),
                    role: "summary".to_string(),
                    selected_skills: Vec::new(),
                    text: compaction.summary.clone(),
                    reasoning: None,
                    attachments: Vec::new(),
                    tools: Vec::new(),
                    subagent_result: None,
                });
            }
            TranscriptEvent::SubagentResult {
                run_id,
                child_session_id,
                agent_name,
                status,
                summary,
                structured_result,
                background: true,
                ..
            } if agent_name != "historian" => {
                let id = format!("subagent-result-{run_id}");
                let view = HistoryMessageView {
                    sequence: record.sequence,
                    id: id.clone(),
                    role: "activity".to_string(),
                    selected_skills: Vec::new(),
                    text: summary.clone(),
                    reasoning: None,
                    attachments: Vec::new(),
                    tools: Vec::new(),
                    subagent_result: Some(SubagentResultView {
                        run_id: run_id.clone(),
                        child_session_id: child_session_id.clone(),
                        agent_name: agent_name.clone(),
                        status: status.clone(),
                        summary: summary.clone(),
                        structured_result: structured_result.clone(),
                    }),
                };
                match messages.iter_mut().find(|message| message.id == id) {
                    Some(existing) => {
                        *existing = HistoryMessageView {
                            sequence: existing.sequence,
                            ..view
                        }
                    }
                    None => messages.push(view),
                }
            }
            _ => {}
        }
    }

    messages
}

fn map_auth_error(error: AuthError) -> ApiError {
    match error {
        AuthError::InvalidCredentials => ApiError::unauthorized("invalid token"),
        AuthError::ExpiredOrUsedCode => {
            ApiError::unauthorized("pairing code expired or already used")
        }
        AuthError::RateLimited => {
            ApiError::rate_limited("too many failed authentication attempts, try again later")
        }
    }
}
