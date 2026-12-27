use super::{API, ISSUER, PLAN_SCOPE, TOKEN};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jwt_simple::prelude::{RS256PublicKey, RSAPublicKeyLike, Token, VerificationOptions};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("letcode/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

#[derive(Deserialize)]
pub(super) struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub expires_in: u64,
    pub scope: Option<String>,
}

#[derive(Debug)]
pub(super) struct ExpiredGrant;

impl std::fmt::Display for ExpiredGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("chatgpt.reauthorize")
    }
}
impl std::error::Error for ExpiredGrant {}

pub(super) async fn exchange(fields: &[(&str, &str)]) -> Result<Tokens> {
    let response = client()?.post(TOKEN).form(fields).send().await?;
    if !response.status().is_success() {
        let status = response.status();
        let error = response
            .json::<serde_json::Value>()
            .await
            .unwrap_or_default();
        if error["error"] == "invalid_grant" {
            return Err(ExpiredGrant.into());
        }
        bail!("ChatGPT OAuth (HTTP {status})")
    }
    let tokens = response
        .json::<Tokens>()
        .await
        .context("chatgpt.invalid_token")?;
    ensure!(
        !tokens.access_token.is_empty() && tokens.expires_in > 0,
        "chatgpt.invalid_token"
    );
    if let Some(scope) = &tokens.scope {
        ensure!(
            scope.split_whitespace().any(|s| s == PLAN_SCOPE),
            "chatgpt.no_consent"
        );
    }
    Ok(tokens)
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
    revocation_endpoint: String,
}

async fn discovery() -> Result<Discovery> {
    let info = client()?
        .get(format!("{ISSUER}/.well-known/openid-configuration"))
        .send()
        .await?
        .error_for_status()?
        .json::<Discovery>()
        .await?;
    ensure!(info.issuer == ISSUER, "chatgpt.invalid_token");
    Ok(info)
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<serde_json::Value>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Identity {
    pub sub: String,
    pub email: Option<String>,
}

pub(super) async fn identity(id_token: &str, id: &str, nonce: &str) -> Result<Identity> {
    let info = discovery().await?;
    let keys = client()?
        .get(info.jwks_uri)
        .send()
        .await?
        .error_for_status()?
        .json::<KeySet>()
        .await?;
    verify(id_token, id, nonce, keys)
}

fn verify(token: &str, id: &str, nonce: &str, keys: KeySet) -> Result<Identity> {
    let header = Token::decode_metadata(token)?;
    let kid = header.key_id().context("missing kid")?;
    let key = keys
        .keys
        .iter()
        .find(|k| k["kid"] == kid && k["kty"] == "RSA" && k.get("alg").is_none_or(|a| a == "RS256"))
        .context("unknown signing key")?;
    let component = |name: &str| -> Result<Vec<u8>> {
        Ok(URL_SAFE_NO_PAD.decode(key[name].as_str().context("invalid signing key")?)?)
    };
    let public = RS256PublicKey::from_components(&component("n")?, &component("e")?)?;
    let opts = VerificationOptions {
        allowed_issuers: Some([ISSUER.to_owned()].into()),
        allowed_audiences: Some([id.to_owned()].into()),
        required_nonce: Some(nonce.into()),
        time_tolerance: Some(jwt_simple::prelude::Duration::from_secs(0)),
        ..Default::default()
    };
    let claims = public.verify_token::<serde_json::Value>(token, Some(opts))?;
    ensure!(
        claims.expires_at.is_some() && claims.custom.get("azp").is_none_or(|v| v == id),
        "invalid ID token"
    );
    Ok(Identity {
        sub: claims
            .subject
            .filter(|s| !s.is_empty())
            .context("missing sub")?,
        email: claims.custom["email"].as_str().map(str::to_owned),
    })
}

pub(super) async fn revoke(id: &str, token: &str) -> Result<()> {
    let info = discovery().await?;
    let url = reqwest::Url::parse(&info.revocation_endpoint)?;
    ensure!(url.scheme() == "https", "invalid revocation endpoint");
    client()?
        .post(url)
        .form(&[
            ("token", token),
            ("token_type_hint", "refresh_token"),
            ("client_id", id),
        ])
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

pub(super) async fn models(token: &str) -> Result<Vec<crate::model::provider_models::RemoteModel>> {
    let response = client()?
        .get(format!("{API}/models"))
        .bearer_auth(token)
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        bail!("chatgpt.reauthorize")
    }
    let page = response.error_for_status()?.json().await?;
    parse_models(page)
}

fn parse_models(
    page: serde_json::Value,
) -> Result<Vec<crate::model::provider_models::RemoteModel>> {
    let mut models = Vec::new();
    for item in page["models"]
        .as_array()
        .context("chatgpt.no_models")?
        .iter()
        .filter(|item| item["visibility"] == "list")
    {
        let id = item["slug"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("chatgpt.no_models")?;
        models.push(crate::model::provider_models::RemoteModel {
            id: id.into(),
            display_name: item["display_name"].as_str().map(str::to_owned),
        });
    }
    ensure!(!models.is_empty(), "chatgpt.no_models");
    Ok(models)
}

#[cfg(test)]
#[path = "../../../tests/internal/model/chatgpt/protocol_tests.rs"]
mod tests;
