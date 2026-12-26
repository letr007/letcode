use super::RetryConfig;
use super::value::required_non_empty;
use crate::model::{
    ModelProviderSettings, ResolvedRuntimeCatalog, catalog::Catalog, resolve_model_catalog,
};
use anyhow::{Result, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelRoute {
    pub provider: String,
    pub model: String,
}

impl ModelRoute {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }

    pub fn display_name(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    pub fn parse(value: &str) -> Result<Self> {
        let value = value.trim();
        let Some((provider, model)) = value.split_once('/') else {
            bail!("model route '{value}' must use provider/model form");
        };
        let provider = required_non_empty("model route provider", provider.to_string())?;
        let model = required_non_empty("model route model", model.to_string())?;
        if model.contains('/') {
            bail!("model route '{value}' must use provider/model form");
        }
        Ok(Self::new(provider, model))
    }
}

pub(super) fn resolve_catalog(
    dir: &Path,
    selected: Option<String>,
    providers: IndexMap<String, ModelProviderSettings>,
    retry: &RetryConfig,
) -> Result<ResolvedRuntimeCatalog> {
    let Some((first, _)) = providers.first() else {
        bail!("config must define at least one provider under [providers]");
    };
    let active = required_non_empty("active_provider", selected.unwrap_or_else(|| first.clone()))?;
    resolve_model_catalog(dir, active, providers, retry, &Catalog::load(dir)?)
}

fn provider_env_var(provider_name: &str, suffix: &str) -> String {
    let normalized = provider_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    format!("{}_{}", normalized, suffix)
}

pub fn provider_api_key_env_var(provider_name: &str) -> String {
    provider_env_var(provider_name, "API_KEY")
}

#[cfg(test)]
#[path = "../../tests/internal/configuration/model/model_tests.rs"]
mod tests;
