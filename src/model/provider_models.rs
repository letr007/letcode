use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::{FailureKind, FailurePhase, ModelFailure, ResolvedProvider};

const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const ANTHROPIC_VERSION: &str = "2023-06-01";
const MAX_ERROR_DETAIL: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RemoteModel {
    pub id: String,
    pub display_name: Option<String>,
}

impl RemoteModel {
    pub(crate) fn config_key(&self, reserved: &mut std::collections::HashSet<String>) -> String {
        use super::route_config::{CONFIG_ID_LIMIT, config_id_char};
        let base: String = self
            .id
            .chars()
            .take(CONFIG_ID_LIMIT)
            .map(|ch| if config_id_char(ch) { ch } else { '-' })
            .collect();
        if base == self.id {
            return base;
        }
        let mut key = base.clone();
        let mut n = 2;
        while !reserved.insert(key.clone()) {
            let suffix = format!("-{n}");
            key = base.clone();
            key.truncate(CONFIG_ID_LIMIT - suffix.len());
            key.push_str(&suffix);
            n += 1;
        }
        key
    }
}

#[derive(Clone, Copy)]
enum Listing {
    OpenAi,
    Anthropic,
    Google,
}

pub(crate) async fn list_provider_models(provider: &ResolvedProvider) -> Result<Vec<RemoteModel>> {
    if let Some(account) = &provider.chatgpt {
        return account.models().await;
    }
    let route = &provider.models[&provider.default_model];
    let listing = match route.protocol_id.as_str() {
        "anthropic" => Listing::Anthropic,
        "google" => Listing::Google,
        _ => Listing::OpenAi,
    };
    let base = provider.endpoint.trim_end_matches('/');
    let endpoint = match listing {
        Listing::Google => format!("{base}/v1beta/models"),
        Listing::OpenAi | Listing::Anthropic => format!("{base}/models"),
    };

    let mut models: Vec<RemoteModel> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut url = reqwest::Url::parse(&endpoint)
            .with_context(|| format!("invalid models endpoint {endpoint}"))?;
        match listing {
            Listing::OpenAi => {}
            Listing::Anthropic => {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("limit", "1000");
                if let Some(after) = &cursor {
                    pairs.append_pair("after_id", after);
                }
            }
            Listing::Google => {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("pageSize", "1000");
                if let Some(token) = &cursor {
                    pairs.append_pair("pageToken", token);
                }
            }
        }
        let mut request = provider
            .transport
            .request(
                reqwest::Method::GET,
                url.as_str(),
                &provider.name,
                &provider.auth,
                &provider.headers,
                &provider.query,
            )
            .map_err(|failure| anyhow::anyhow!("{failure}"))?
            .timeout(LIST_TIMEOUT);
        if matches!(listing, Listing::Anthropic) {
            request = request.header("anthropic-version", ANTHROPIC_VERSION);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("failed to reach {endpoint}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .with_context(|| format!("failed to read response from {endpoint}"))?;
        if !status.is_success() {
            let credential = provider.auth.credential.as_deref().unwrap_or_default();
            let detail = ModelFailure::new(FailurePhase::Transport, FailureKind::InvalidRequest)
                .with_detail_redacted(truncate(&body), &[credential]);
            bail!("{endpoint} returned {status}: {}", detail.detail());
        }
        let page: Value = serde_json::from_str(&body)
            .with_context(|| format!("{endpoint} did not return JSON"))?;
        let next = parse_page(listing, &page, &mut models)
            .with_context(|| format!("unexpected models response from {endpoint}"))?;
        match next {
            Some(token) if cursor.as_deref() != Some(token.as_str()) => cursor = Some(token),
            _ => break,
        }
    }

    let mut seen = std::collections::HashSet::new();
    models.retain(|model| seen.insert(model.id.clone()));
    Ok(models)
}

fn parse_page(
    listing: Listing,
    page: &Value,
    out: &mut Vec<RemoteModel>,
) -> Result<Option<String>> {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    match listing {
        Listing::OpenAi | Listing::Anthropic => {
            let data = page
                .get("data")
                .and_then(Value::as_array)
                .context("missing `data` array")?;
            for item in data {
                if let Some(id) = text(item, "id") {
                    out.push(RemoteModel {
                        id,
                        display_name: text(item, "display_name"),
                    });
                }
            }
            let has_more = page.get("has_more").and_then(Value::as_bool) == Some(true);
            Ok(match listing {
                Listing::Anthropic if has_more => text(page, "last_id"),
                _ => None,
            })
        }
        Listing::Google => {
            let data = page
                .get("models")
                .and_then(Value::as_array)
                .context("missing `models` array")?;
            for item in data {
                if let Some(name) = text(item, "name") {
                    let id = name.strip_prefix("models/").unwrap_or(&name).to_string();
                    out.push(RemoteModel {
                        id,
                        display_name: text(item, "displayName"),
                    });
                }
            }
            Ok(text(page, "nextPageToken"))
        }
    }
}

fn truncate(body: &str) -> String {
    let body = body.trim();
    match body.char_indices().nth(MAX_ERROR_DETAIL) {
        Some((index, _)) => format!("{}…", &body[..index]),
        None => body.to_string(),
    }
}

#[cfg(test)]
#[path = "../../tests/internal/model/provider_models/provider_models_tests.rs"]
mod tests;
