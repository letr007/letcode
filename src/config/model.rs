use super::{
    ModelProviderSettings, ProviderReviewerBackend, RawAppConfig, RetryConfig, ReviewerBackend,
    required_non_empty,
};
use crate::model_runtime::{ResolvedRuntimeCatalog, catalog::Catalog, resolve_model_catalog};
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use std::path::Path;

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
    resolve_model_catalog(active, providers, retry, &Catalog::load(dir)?)
}

pub(super) fn apply_reviewer_backend(raw: &mut RawAppConfig) -> Result<()> {
    let Some(reviewer) = raw
        .agents
        .as_ref()
        .and_then(|agents| agents.reviewer.as_ref())
    else {
        return Ok(());
    };
    let Some(backend) = reviewer.backend else {
        return Ok(());
    };
    let provider = reviewer.provider.clone().or_else(|| {
        reviewer.allowed_models.first().and_then(|route| {
            route
                .split_once('/')
                .map(|(provider, _)| provider.to_string())
        })
    });
    let Some(provider) = provider else {
        if backend == ReviewerBackend::Jev {
            bail!(
                "agents.reviewer.backend = \"jev\" requires agents.reviewer.provider or allowed_models"
            );
        }
        return Ok(());
    };
    let provider = raw
        .providers
        .get_mut(&provider)
        .ok_or_else(|| anyhow!("agents.reviewer references unknown provider '{provider}'"))?;
    provider.reviewer = (backend == ReviewerBackend::Jev).then_some(ProviderReviewerBackend::Jev);
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/internal/config/model/tests.rs"]
mod tests;
