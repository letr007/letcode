use super::{API, Account, ISSUER, Profile, account, protocol};
use anyhow::{Context, Result, bail, ensure};
use axum::{Router, extract::Query, http::StatusCode, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

pub(crate) struct Login {
    pub url: String,
    listener: TcpListener,
    dir: PathBuf,
    account: Option<String>,
    input: CallbackInput,
    reply: oneshot::Receiver<Callback>,
    nonce: String,
    verifier: String,
}

#[derive(Deserialize)]
struct Callback {
    iss: Option<String>,
    code: Option<String>,
    state: String,
    client_id: Option<String>,
    error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct CallbackInput {
    redirect: String,
    state: String,
    sender: Arc<Mutex<Option<oneshot::Sender<Callback>>>>,
}

impl CallbackInput {
    pub(crate) fn paste(&self, url: &str) -> Result<()> {
        let query = url
            .trim()
            .strip_prefix(&self.redirect)
            .and_then(|s| s.strip_prefix('?'))
            .filter(|s| !s.contains('#'))
            .context("chatgpt.invalid_callback")?;
        let uri = format!("/auth/callback?{query}")
            .parse::<axum::http::Uri>()
            .map_err(|_| anyhow::anyhow!("chatgpt.invalid_callback"))?;
        let Query(callback) = Query::<Callback>::try_from_uri(&uri)
            .map_err(|_| anyhow::anyhow!("chatgpt.invalid_callback"))?;
        self.submit(callback)
    }

    fn submit(&self, reply: Callback) -> Result<()> {
        ensure!(
            reply.state == self.state
                && reply.iss.as_ref().is_none_or(|iss| iss == ISSUER)
                && (reply.error.is_some() || reply.code.as_ref().is_some_and(|c| !c.is_empty())),
            "chatgpt.invalid_callback"
        );
        if let Some(sender) = self.sender.lock().unwrap().take() {
            let _ = sender.send(reply);
        }
        Ok(())
    }
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("chatgpt.random"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Login {
    pub(crate) async fn start(dir: &Path, account: Option<String>) -> Result<Self> {
        if let Some(id) = &account {
            ensure!(
                super::profiles(dir)?.iter().any(|p| p.id == *id),
                "chatgpt.unknown_account"
            );
        }
        let host_id = account::host_id(dir).await?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("chatgpt.callback")?;
        let redirect = format!("http://{}/auth/callback", listener.local_addr()?);
        let state = random()?;
        let nonce = random()?;
        let verifier = random()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = reqwest::Url::parse(&format!("{ISSUER}/api/accounts/authorize"))?;
        url.query_pairs_mut().extend_pairs([
            (
                "client_id",
                account.as_deref().unwrap_or("dynamic_agent_client"),
            ),
            ("ext_agent_host_id", &host_id),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            (
                "scope",
                "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
            ),
            ("resource", API),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        if account.is_none() {
            url.query_pairs_mut()
                .append_pair("agent_name_hint", "Letcode");
        }
        let (tx, reply) = oneshot::channel();
        let input = CallbackInput {
            redirect,
            state,
            sender: Arc::new(Mutex::new(Some(tx))),
        };
        Ok(Self {
            url: url.into(),
            listener,
            dir: dir.to_owned(),
            account,
            input,
            reply,
            nonce,
            verifier,
        })
    }

    pub(crate) fn callback(&self) -> CallbackInput {
        self.input.clone()
    }

    pub(crate) async fn finish(self) -> Result<Profile> {
        let redirect = self.input.redirect.clone();
        let callback = tokio::time::timeout(
            Duration::from_secs(300),
            receive(self.listener, self.input, self.reply),
        )
        .await
        .context("chatgpt.timeout")??;
        if callback.error.is_some() {
            bail!("chatgpt.denied")
        }
        let id = match self.account {
            Some(saved) => {
                ensure!(
                    callback.client_id.as_ref().is_none_or(|id| id == &saved),
                    "chatgpt.account_changed"
                );
                saved
            }
            None => callback
                .client_id
                .filter(|s| !s.is_empty() && s != "dynamic_agent_client")
                .context("chatgpt.invalid_token")?,
        };
        let code = callback.code.context("chatgpt.denied")?;
        let tokens = protocol::exchange(&[
            ("grant_type", "authorization_code"),
            ("client_id", &id),
            ("code", &code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &redirect),
            ("resource", API),
        ])
        .await?;
        let identity = protocol::identity(
            tokens
                .id_token
                .as_deref()
                .context("chatgpt.invalid_token")?,
            &id,
            &self.nonce,
        )
        .await
        .context("chatgpt.invalid_token")?;
        Account::new(&self.dir, &id)
            .save_login(identity, tokens)
            .await
    }
}

async fn receive(
    listener: TcpListener,
    input: CallbackInput,
    rx: oneshot::Receiver<Callback>,
) -> Result<Callback> {
    let app = Router::new()
        .route(
            "/auth/callback",
            get(move |Query(reply): Query<Callback>| async move {
                if input.submit(reply).is_err() {
                    return (StatusCode::BAD_REQUEST, "Invalid sign-in callback.");
                }
                (
                    StatusCode::OK,
                    "Return to Letcode to check your sign-in. You can close this tab.",
                )
            }),
        )
        .layer(axum::middleware::map_response(
            |mut response: axum::response::Response| async move {
                response
                    .headers_mut()
                    .insert("cache-control", "no-store".parse().unwrap());
                response
                    .headers_mut()
                    .insert("referrer-policy", "no-referrer".parse().unwrap());
                response
            },
        ));
    let server = axum::serve(listener, app);
    tokio::select! {
        result=std::future::IntoFuture::into_future(server)=>{result?;bail!("chatgpt.callback")},
        callback=rx=>Ok(callback?)
    }
}
