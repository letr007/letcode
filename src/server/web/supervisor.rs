use std::future::IntoFuture;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::ResolvedServerSettings;
use super::auth::AuthManager;
use super::directory::DirectoryListing;
use super::protocol::ApiError;
use super::push::{PushManager, PushNotificationPayload};
use super::routes::{
    GlobalState, build_global_router, global_origin_and_cors, require_global_auth,
};
use super::workspace::{OpenRemoteWorkspaceInput, WorkspaceManager};

mod chatgpt;

#[derive(Clone)]
struct Supervisor {
    logins: chatgpt::Logins,
    workspaces: Arc<WorkspaceManager>,
    client: reqwest::Client,
    push: Arc<PushManager>,
    global: GlobalState,
}

pub(super) fn local_access_url(addr: SocketAddr) -> String {
    let ip = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    format!("http://{}", SocketAddr::new(ip, addr.port()))
}

pub(crate) struct ServerStartup<'a> {
    pub local_addr: SocketAddr,
    pub public_url: Option<&'a str>,
    pub generated_token: Option<&'a str>,
    pub web_enabled: bool,
    pub has_web_assets: bool,
    pub pairing_url: Option<String>,
    pub browser_url: Option<&'a str>,
}

pub(crate) async fn run(
    config_path: std::path::PathBuf,
    settings: ResolvedServerSettings,
    installation_id: String,
    on_ready: impl FnOnce(ServerStartup<'_>),
) -> Result<()> {
    let listener = TcpListener::bind(settings.bind)
        .await
        .with_context(|| format!("failed to bind server on {}", settings.bind))?;
    let local_addr = listener.local_addr()?;
    let local_url = local_access_url(local_addr);
    let config_dir = crate::configuration::config_dir_of(&config_path);
    let auth = Arc::new(AuthManager::new(
        settings.token.clone(),
        settings.cors_origins.clone(),
    )?);
    let push = Arc::new(PushManager::load_or_create(
        &config_dir,
        settings.push_enabled,
        settings.push_idle_delay_secs,
    )?);
    let workspaces = Arc::new(WorkspaceManager::new(
        &config_dir,
        config_path.clone(),
        installation_id,
        local_url.clone(),
        std::env::current_dir()?,
    )?);
    let global = GlobalState {
        auth: auth.clone(),
        push: push.clone(),
        config_path: config_path.clone(),
        web_enabled: settings.web_enabled,
        config_write: Arc::new(tokio::sync::Mutex::new(())),
    };
    let state = Supervisor {
        logins: Default::default(),
        workspaces: workspaces.clone(),
        client: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()?,
        push,
        global: global.clone(),
    };
    if config_path.exists() {
        workspaces.start(workspaces.default_id()).await?;
    }
    let router = build_router(state, global, settings.web_enabled);
    let base_url = settings.public_url.as_deref().unwrap_or(&local_url);
    let pairing_url = if settings.web_enabled {
        auth.issue_pair_code()
            .inspect_err(|error| tracing::warn!(%error, "failed to issue pairing code"))
            .ok()
            .map(|code| format!("{base_url}/pair?code={code}"))
    } else {
        None
    };
    on_ready(ServerStartup {
        local_addr,
        public_url: settings.public_url.as_deref(),
        generated_token: auth.is_generated().then(|| auth.master_token()),
        web_enabled: settings.web_enabled,
        has_web_assets: super::assets::has_embedded_assets(),
        pairing_url,
        browser_url: (settings.web_enabled && settings.open_browser).then_some(base_url),
    });
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = stop_rx.changed().await;
    })
    .into_future();
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result.context("supervisor HTTP server failed"),
        _ = super::shutdown_signal() => Ok(()),
    };
    let _ = stop_tx.send(true);
    workspaces.shutdown().await;
    result
}

fn build_router(state: Supervisor, global: GlobalState, web_enabled: bool) -> Router {
    let protected = Router::new()
        .route("/v1/workspaces", get(list).post(open))
        .route("/v1/workspaces/remote/probe", post(probe_remote))
        .route("/v1/workspaces/remote", post(open_remote))
        .route("/v1/workspaces/remote/connect", post(connect_remote))
        .route(
            "/v1/workspaces/{id}/client",
            post(sync_remote).delete(disconnect_remote),
        )
        .route(
            "/v1/workspaces/{id}/client/directories",
            get(remote_directories),
        )
        .route("/v1/workspaces/{id}/client/open", post(open_on_client))
        .route("/v1/workspaces/{id}/remote/stop", post(stop_remote))
        .route("/v1/workspaces/{id}/remote", delete(remove_remote))
        .route("/v1/workspaces/directories", get(directories))
        .route("/v1/workspaces/{id}", delete(remove))
        .route("/v1/workspaces/{id}/start", post(start))
        .route("/v1/workspaces/{id}/stop", post(stop))
        .route("/w/{id}/{*path}", any(proxy))
        .route("/w/{id}/v1/settings", patch(workspace_settings))
        .route("/v1/settings", patch(settings))
        .route("/v1/setup", post(setup))
        .merge(chatgpt::routes())
        .route("/v1/{*path}", any(default_proxy))
        .layer(middleware::from_fn_with_state(
            global.clone(),
            require_global_auth,
        ))
        .layer(middleware::from_fn_with_state(
            global.clone(),
            global_origin_and_cors,
        ))
        .with_state(state.clone());
    let callbacks = Router::new()
        .route("/_internal/workspaces/{id}/push", post(relay_push))
        .with_state(state);
    let mut router = build_global_router(global)
        .merge(protected)
        .merge(callbacks);
    if web_enabled {
        router = router.fallback(super::assets::serve_web_asset);
    }
    router
}

async fn list(State(state): State<Supervisor>) -> Json<serde_json::Value> {
    Json(json!({
        "setup_required": !state.global.config_path.exists(),
        "default_workspace_id": state.workspaces.default_id(),
        "workspaces": state.workspaces.list().await,
        "remote_clients": state.workspaces.remote_clients(),
    }))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SetupInput {
    ChatGpt {
        chatgpt_account: String,
        model: String,
    },
    Provider {
        base_url: String,
        api_key: String,
        model: String,
    },
}

async fn setup(
    State(state): State<Supervisor>,
    Json(input): Json<SetupInput>,
) -> Result<StatusCode, ApiError> {
    let _write = state.global.config_write.lock().await;
    let config_path = state.global.config_path.clone();
    tokio::task::spawn_blocking(move || match input {
        SetupInput::ChatGpt {
            chatgpt_account,
            model,
        } => crate::configuration::initialize_chatgpt(&config_path, &chatgpt_account, &model),
        SetupInput::Provider {
            base_url,
            api_key,
            model,
        } => crate::configuration::initialize_config(&config_path, &base_url, &api_key, &model),
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))?
    .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct DirectoryQuery {
    path: Option<std::path::PathBuf>,
}

async fn directories(
    Query(query): Query<DirectoryQuery>,
) -> Result<Json<DirectoryListing>, ApiError> {
    let path = match query.path {
        Some(path) => path,
        None => std::env::current_dir().map_err(|error| ApiError::internal(error.to_string()))?,
    };
    let listing = tokio::task::spawn_blocking(move || DirectoryListing::read(&path))
        .await
        .map_err(|error| ApiError::internal(error.to_string()))?
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(listing))
}

#[derive(Deserialize)]
struct OpenWorkspace {
    path: String,
}

async fn open(
    State(state): State<Supervisor>,
    Json(input): Json<OpenWorkspace>,
) -> Result<impl IntoResponse, ApiError> {
    let workspace = state
        .workspaces
        .open(&input.path)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(workspace))
}

#[derive(Deserialize)]
struct ProbeRemoteWorkspace {
    url: String,
    token: String,
}

async fn probe_remote(
    State(state): State<Supervisor>,
    Json(input): Json<ProbeRemoteWorkspace>,
) -> Result<impl IntoResponse, ApiError> {
    let probe = state
        .workspaces
        .probe_remote(&input.url, &input.token)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(probe))
}

async fn open_remote(
    State(state): State<Supervisor>,
    Json(input): Json<OpenRemoteWorkspaceInput>,
) -> Result<impl IntoResponse, ApiError> {
    let workspace = state
        .workspaces
        .open_remote(input)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(workspace))
}

async fn connect_remote(
    State(state): State<Supervisor>,
    Json(input): Json<OpenRemoteWorkspaceInput>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .workspaces
        .connect_remote(input)
        .await
        .map(Json)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))
}

async fn sync_remote(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .workspaces
        .sync_remote(&id)
        .await
        .map(Json)
        .map_err(|error| ApiError::conflict(format!("{error:#}")))
}

async fn disconnect_remote(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state
        .workspaces
        .disconnect_remote(&id)
        .await
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remote_directories(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    let endpoint = state
        .workspaces
        .remote_client_endpoint(&id)
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    let mut path = "/v1/workspaces/directories".to_string();
    if let Some(query) = request.uri().query() {
        path.push('?');
        path.push_str(query);
    }
    forward_to(&state, endpoint, &path, request).await
}

async fn open_on_client(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
    Json(input): Json<OpenWorkspace>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .workspaces
        .open_on_client(&id, &input.path)
        .await
        .map(Json)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))
}

async fn stop_remote(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state
        .workspaces
        .stop_remote(&id)
        .await
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_remote(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state
        .workspaces
        .remove_remote(&id)
        .await
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn start(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let workspace = state
        .workspaces
        .start(&id)
        .await
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    Ok(Json(workspace))
}

async fn stop(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state
        .workspaces
        .stop(&id)
        .await
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state
        .workspaces
        .remove(&id)
        .await
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn proxy(
    State(state): State<Supervisor>,
    Path((id, _path)): Path<(String, String)>,
    request: Request,
) -> Result<Response, ApiError> {
    let prefix = format!("/w/{id}");
    let path = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("");
    let path = path
        .strip_prefix(&prefix)
        .ok_or_else(|| ApiError::bad_request("invalid workspace route"))?;
    let path = path.to_string();
    forward(&state, &id, &path, request).await
}

async fn default_proxy(
    State(state): State<Supervisor>,
    request: Request,
) -> Result<Response, ApiError> {
    let path = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/")
        .to_string();
    forward(&state, state.workspaces.default_id(), &path, request).await
}

async fn settings(
    State(state): State<Supervisor>,
    uri: Uri,
    Json(payload): Json<serde_json::Value>,
) -> Result<Response, ApiError> {
    apply_settings(&state, state.workspaces.default_id(), &uri, payload).await
}

async fn workspace_settings(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
    uri: Uri,
    Json(payload): Json<serde_json::Value>,
) -> Result<Response, ApiError> {
    if state
        .workspaces
        .is_remote(&id)
        .map_err(|error| ApiError::conflict(format!("{error:#}")))?
    {
        let path = match uri.query() {
            Some(query) => format!("/v1/settings?{query}"),
            None => "/v1/settings".to_string(),
        };
        let request = Request::builder()
            .method("PATCH")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload.to_string()))
            .map_err(|error| ApiError::internal(error.to_string()))?;
        return forward(&state, &id, &path, request).await;
    }
    apply_settings(&state, &id, &uri, payload).await
}

async fn apply_settings(
    state: &Supervisor,
    id: &str,
    uri: &Uri,
    mut payload: serde_json::Value,
) -> Result<Response, ApiError> {
    let parsed: super::protocol::UpdateSettingsRequest = serde_json::from_value(payload.clone())
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let has_engine_updates = parsed.model_id.is_some()
        || parsed.reasoning_effort.is_some()
        || parsed.permission_mode.is_some()
        || parsed.fast_mode.is_some()
        || parsed.fake_client.is_some()
        || parsed.toggle_mcp_server.is_some();
    if !has_engine_updates && parsed.redact_enabled.is_none() {
        return Err(ApiError::bad_request("no settings fields provided"));
    }
    if has_engine_updates {
        let object = payload.as_object_mut().expect("settings is an object");
        object.remove("redact_enabled");
        let request = Request::builder()
            .method("PATCH")
            .uri(uri.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload.to_string()))
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let path = match uri.query() {
            Some(query) => format!("/v1/settings?{query}"),
            None => "/v1/settings".to_string(),
        };
        let response = forward(state, id, &path, request).await?;
        if !response.status().is_success() {
            return Ok(response);
        }
    }
    if let Some(enabled) = parsed.redact_enabled {
        let _guard = state.global.config_write.lock().await;
        super::routes::persist_redact_switch(state.global.config_path.clone(), enabled).await?;
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn forward(
    state: &Supervisor,
    id: &str,
    path: &str,
    request: Request,
) -> Result<Response, ApiError> {
    let resource = path
        .strip_prefix("/v1/")
        .and_then(|rest| rest.split(['/', '?']).next());
    let endpoint = if matches!(resource, Some("config" | "agents"))
        && state
            .workspaces
            .is_remote(id)
            .map_err(|error| ApiError::conflict(format!("{error:#}")))?
    {
        state.workspaces.remote_client_endpoint(id)
    } else {
        state.workspaces.endpoint(id).await
    }
    .map_err(|error| ApiError::conflict(format!("{error:#}")))?;
    forward_to(state, endpoint, path, request).await
}

async fn forward_to(
    state: &Supervisor,
    endpoint: super::workspace::WorkerEndpoint,
    path: &str,
    request: Request,
) -> Result<Response, ApiError> {
    let url = format!("{}{path}", endpoint.base_url);
    let (parts, body) = request.into_parts();
    let mut headers = parts.headers;
    strip_hop_headers(&mut headers);
    headers.remove(header::AUTHORIZATION);
    headers.remove(header::COOKIE);
    headers.remove(header::HOST);
    headers.remove(header::ORIGIN);
    headers.remove("x-forwarded-host");
    headers.remove("x-forwarded-proto");
    let response = state
        .client
        .request(parts.method, url)
        .headers(headers)
        .bearer_auth(&endpoint.token)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await
        .map_err(|error| ApiError::internal(format!("workspace request failed: {error}")))?;
    let status = response.status();
    let mut headers = response.headers().clone();
    strip_hop_headers(&mut headers);
    headers.remove(header::SET_COOKIE);
    let stream = futures_util::stream::try_unfold(response, |mut response| async move {
        response
            .chunk()
            .await
            .map(|chunk| chunk.map(|chunk| (chunk, response)))
    });
    let mut result = Response::new(Body::from_stream(stream));
    *result.status_mut() = status;
    *result.headers_mut() = headers;
    Ok(result)
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    let nominated = headers
        .get(header::CONNECTION)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .map(|name| name.trim().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for name in nominated {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

async fn relay_push(
    State(state): State<Supervisor>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<PushNotificationPayload>,
) -> Result<StatusCode, ApiError> {
    let endpoint = state
        .workspaces
        .endpoint(&id)
        .await
        .map_err(|_| ApiError::unauthorized("worker is not running"))?;
    if endpoint.remote {
        return Err(ApiError::unauthorized(
            "remote workspaces cannot relay local push",
        ));
    }
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bool::from(supplied.as_bytes().ct_eq(endpoint.token.as_bytes())) {
        return Err(ApiError::unauthorized("invalid worker credentials"));
    }
    state.push.send_notification(payload).await;
    Ok(StatusCode::NO_CONTENT)
}
