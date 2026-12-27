use super::{ModelRoute, ProviderConfig};
use crate::model::ProviderReviewerBackend;
use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Bounds one whole Jev review call, which sits on the permission path of the
/// turn that waits for it.
pub(super) const DEFAULT_JEV_REVIEW_TIMEOUT_SECS: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
    Safe,
    #[default]
    Default,
    Auto,
    #[serde(alias = "solo")]
    Yolo,
}

#[derive(Debug, Clone)]
pub struct PermissionsConfig {
    pub mode: PermissionMode,
}

/// Typesafe Jev reviewer: `POST {base_url}/v1/systemone` with a `state` object
/// and one `choice` question, answered with probabilities instead of prose.
///
/// Resolved from the provider the reviewer route names, so the recorded route
/// and the backend that answered it are the same provider/model pair.
#[derive(Clone)]
pub struct JevReviewConfig {
    pub provider: String,
    pub base_url: String,
    pub endpoint: String,
    pub model: String,
    pub credential: String,
    pub timeout_secs: u64,
}

impl std::fmt::Debug for JevReviewConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JevReviewConfig")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("credential", &"<redacted>")
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawPermissionsConfig {
    mode: Option<PermissionMode>,
}

pub(super) fn build_permissions_config(raw: RawPermissionsConfig) -> Result<PermissionsConfig> {
    Ok(PermissionsConfig {
        mode: raw.mode.unwrap_or_default(),
    })
}

/// Typesafe Jev settings when `route` names a provider that declares
/// `reviewer = "jev"`. The provider supplies the endpoint and credential it is
/// reached with; the route supplies the model id.
pub(crate) fn jev_review_for_route(
    providers: &IndexMap<String, ProviderConfig>,
    route: &ModelRoute,
) -> Option<JevReviewConfig> {
    let provider = providers.get(&route.provider)?;
    if provider.reviewer != Some(ProviderReviewerBackend::Jev) {
        return None;
    }
    let endpoint = provider
        .jev_endpoint
        .clone()
        .unwrap_or_else(|| format!("{}/v1/systemone", provider.base_url.trim_end_matches('/')));
    Some(JevReviewConfig {
        provider: route.provider.clone(),
        base_url: provider.base_url.clone(),
        endpoint,
        model: route.model.clone(),
        credential: provider.api_key.clone(),
        timeout_secs: DEFAULT_JEV_REVIEW_TIMEOUT_SECS,
    })
}
