use super::{ApiError, Json, Router, State, Supervisor, post};
use crate::model::chatgpt::{self, Account, CallbackInput, Login, Profile};
use axum::routing::get;
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

pub(super) type Logins = Arc<Mutex<HashMap<String, Attempt>>>;

pub(super) struct Attempt {
    callback: CallbackInput,
    task: JoinHandle<anyhow::Result<Profile>>,
    started: Instant,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) fn routes() -> Router<Supervisor> {
    Router::new()
        .route("/v1/config/chatgpt/accounts", get(accounts))
        .route("/v1/config/chatgpt/login", post(login))
        .route("/v1/config/chatgpt/poll", post(poll))
        .route("/v1/config/chatgpt/models", post(models))
        .route("/v1/config/chatgpt/logout", post(logout))
}

fn failure(error: anyhow::Error) -> ApiError {
    let message = error.to_string();
    let key = if message.starts_with("chatgpt.") {
        &message
    } else {
        "chatgpt.failed"
    };
    ApiError::bad_request(key)
}

fn dir(state: &Supervisor) -> std::path::PathBuf {
    crate::configuration::config_dir_of(&state.global.config_path)
}

async fn accounts(State(state): State<Supervisor>) -> Result<Json<Vec<Profile>>, ApiError> {
    chatgpt::profiles(&dir(&state)).map(Json).map_err(failure)
}

#[derive(Deserialize)]
struct Start {
    account: Option<String>,
}

async fn login(
    State(state): State<Supervisor>,
    Json(input): Json<Start>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let login = Login::start(&dir(&state), input.account)
        .await
        .map_err(failure)?;
    let ticket = super::super::auth::random_token(32).map_err(failure)?;
    let response = serde_json::json!({"ticket":ticket,"url":login.url});
    let callback = login.callback();
    let mut logins = state.logins.lock().unwrap();
    logins.retain(|_, attempt| attempt.started.elapsed() < Duration::from_secs(600));
    logins.insert(
        ticket,
        Attempt {
            callback,
            task: tokio::spawn(login.finish()),
            started: Instant::now(),
        },
    );
    Ok(Json(response))
}

#[derive(Deserialize)]
struct Poll {
    ticket: String,
    callback: Option<String>,
    #[serde(default)]
    cancel: bool,
}

async fn poll(
    State(state): State<Supervisor>,
    Json(input): Json<Poll>,
) -> Result<Json<Option<Profile>>, ApiError> {
    let mut attempt = {
        let mut logins = state.logins.lock().unwrap();
        if input.cancel {
            logins.remove(&input.ticket);
            return Ok(Json(None));
        }
        let current = logins
            .get(&input.ticket)
            .ok_or_else(|| ApiError::bad_request("chatgpt.timeout"))?;
        if let Some(url) = input.callback {
            current.callback.paste(&url).map_err(failure)?;
        }
        if !current.task.is_finished() {
            return Ok(Json(None));
        }
        logins.remove(&input.ticket).unwrap()
    };
    let result = (&mut attempt.task)
        .await
        .map_err(|_| ApiError::internal("chatgpt.failed"))?;
    result.map(|p| Json(Some(p))).map_err(failure)
}

#[derive(Deserialize)]
struct Selected {
    account: String,
}

async fn models(
    State(state): State<Supervisor>,
    Json(input): Json<Selected>,
) -> Result<Json<Vec<crate::model::provider_models::RemoteModel>>, ApiError> {
    Account::new(&dir(&state), &input.account)
        .models()
        .await
        .map(Json)
        .map_err(failure)
}

async fn logout(
    State(state): State<Supervisor>,
    Json(input): Json<Selected>,
) -> Result<axum::http::StatusCode, ApiError> {
    Account::new(&dir(&state), &input.account)
        .logout()
        .await
        .map_err(failure)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
