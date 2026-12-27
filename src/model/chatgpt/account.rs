use super::{
    API,
    protocol::{self, Identity, Tokens},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Account {
    dir: PathBuf,
    pub id: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Profile {
    pub id: String,
    pub label: String,
    pub signed_in: bool,
}

#[derive(Serialize, Deserialize)]
struct Session {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    scope: String,
}

#[derive(Serialize, Deserialize)]
struct Registration {
    identity: Identity,
    session: Option<Session>,
}

impl Registration {
    fn profile(&self, id: &str) -> Profile {
        let suffix = &id[id.char_indices().rev().nth(5).map_or(0, |(i, _)| i)..];
        Profile {
            id: id.into(),
            label: format!(
                "{} · {suffix}",
                self.identity.email.as_deref().unwrap_or("ChatGPT")
            ),
            signed_in: self.session.is_some(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    host_id: String,
    accounts: BTreeMap<String, Registration>,
}

impl Store {
    fn read(dir: &Path) -> Result<Self> {
        match fs::read(dir.join("chatgpt.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("chatgpt.storage"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).context("chatgpt.storage"),
        }
    }

    fn save(&self, dir: &Path) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec(self)?)?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join("chatgpt.json"))?;
        Ok(())
    }
}

async fn lock(dir: &Path) -> Result<File> {
    fs::create_dir_all(dir)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(dir.join(".chatgpt.lock"))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(50)).await
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

pub(crate) fn profiles(dir: &Path) -> Result<Vec<Profile>> {
    Ok(Store::read(dir)?
        .accounts
        .iter()
        .map(|(id, r)| r.profile(id))
        .collect())
}

fn uuid(mut bytes: [u8; 16], version: u8) -> String {
    bytes[6] = (bytes[6] & 15) | (version << 4);
    bytes[8] = (bytes[8] & 63) | 128;
    let raw = format!("{:032x}", u128::from_be_bytes(bytes));
    format!(
        "{}-{}-{}-{}-{}",
        &raw[..8],
        &raw[8..12],
        &raw[12..16],
        &raw[16..20],
        &raw[20..]
    )
}

pub(super) async fn host_id(dir: &Path) -> Result<String> {
    let _lock = lock(dir).await?;
    let mut store = Store::read(dir)?;
    if store.host_id.is_empty() {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("chatgpt.random"))?;
        store.host_id = format!("urn:uuid:{}", uuid(bytes, 4));
        store.save(dir)?;
    }
    Ok(store.host_id)
}

pub(in crate::model) fn request_failure(error: anyhow::Error) -> crate::model::ModelFailure {
    use crate::model::{FailureKind, FailurePhase, ModelFailure};
    if let Some(problem) = error.downcast_ref::<reqwest::Error>() {
        let kind = if problem.is_timeout() {
            FailureKind::Timeout
        } else {
            FailureKind::Http
        };
        ModelFailure::new(FailurePhase::Transport, kind).with_code("network_error")
    } else {
        ModelFailure::new(FailurePhase::Prepare, FailureKind::Authentication)
            .with_code("chatgpt_auth")
            .with_detail("Sign in to ChatGPT in provider settings")
    }
}

impl Account {
    pub(crate) fn new(dir: &Path, id: &str) -> Self {
        Self {
            dir: dir.to_owned(),
            id: id.into(),
        }
    }

    pub(super) fn session_id(&self, session: &str) -> String {
        let digest = Sha256::digest(format!("letcode:chatgpt:{}\0{session}", self.id));
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        uuid(bytes, 8)
    }

    pub(super) async fn save_login(&self, identity: Identity, tokens: Tokens) -> Result<Profile> {
        let _lock = lock(&self.dir).await?;
        let mut store = Store::read(&self.dir)?;
        if let Some(old) = store.accounts.get(&self.id) {
            ensure!(old.identity.sub == identity.sub, "chatgpt.account_changed");
        }
        let session = Session {
            access_token: tokens.access_token,
            refresh_token: tokens
                .refresh_token
                .filter(|t| !t.is_empty())
                .context("chatgpt.no_consent")?,
            expires_at: protocol::now().saturating_add(tokens.expires_in),
            scope: tokens.scope.context("chatgpt.no_consent")?,
        };
        let registration = Registration {
            identity,
            session: Some(session),
        };
        let profile = registration.profile(&self.id);
        store.accounts.insert(self.id.clone(), registration);
        store.save(&self.dir)?;
        Ok(profile)
    }

    pub(crate) async fn access_token(&self) -> Result<String> {
        let _lock = lock(&self.dir).await?;
        let mut store = Store::read(&self.dir)?;
        let registration = store
            .accounts
            .get_mut(&self.id)
            .context(protocol::ExpiredGrant)?;
        let session = registration
            .session
            .as_mut()
            .context(protocol::ExpiredGrant)?;
        if session.expires_at > protocol::now() + 60 {
            return Ok(session.access_token.clone());
        }
        let tokens = match protocol::exchange(&[
            ("grant_type", "refresh_token"),
            ("client_id", &self.id),
            ("refresh_token", &session.refresh_token),
            ("resource", API),
        ])
        .await
        {
            Ok(tokens) => tokens,
            Err(error) if error.is::<protocol::ExpiredGrant>() => {
                registration.session = None;
                store.save(&self.dir)?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        if let Some(new) = tokens.refresh_token.filter(|token| !token.is_empty()) {
            session.refresh_token = new
        }
        if let Some(scope) = tokens.scope {
            session.scope = scope
        }
        session.expires_at = protocol::now().saturating_add(tokens.expires_in);
        session.access_token = tokens.access_token.clone();
        store.save(&self.dir)?;
        Ok(tokens.access_token)
    }

    pub(crate) async fn models(&self) -> Result<Vec<crate::model::provider_models::RemoteModel>> {
        protocol::models(&self.access_token().await?).await
    }

    pub(crate) async fn logout(&self) -> Result<()> {
        let _lock = lock(&self.dir).await?;
        let mut store = Store::read(&self.dir)?;
        let Some(session) = store
            .accounts
            .get_mut(&self.id)
            .and_then(|r| r.session.take())
        else {
            return Ok(());
        };
        let result = protocol::revoke(&self.id, &session.refresh_token).await;
        store.save(&self.dir)?;
        result.context("chatgpt.revocation_failed")
    }
}
