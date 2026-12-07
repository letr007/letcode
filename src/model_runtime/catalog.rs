use crate::model_runtime::catalog::types::{SNAPSHOT_SCHEMA_VERSION, Snapshot};
use anyhow::{Context, Result, bail};
use futures_util::stream::{self, StreamExt};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod normalize;
mod types;

pub use types::ModelMetadata;

const CACHE_FILE: &str = "model_catalog.json";
const BUILTIN_SNAPSHOT: &str = include_str!("catalog/snapshot.json");
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENT_FETCHES: usize = 8;
const MAX_FETCH_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct CatalogUpdateProgress<'a> {
    pub completed: usize,
    pub total: usize,
    pub item: &'a str,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    models: Vec<ModelMetadata>,
    canonical: BTreeMap<String, usize>,
    aliases: BTreeMap<String, AliasTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AliasTarget {
    Unique(usize),
    Ambiguous,
}

#[derive(Debug, Clone, Copy)]
enum FetchTarget {
    Models,
    Api,
    Provider(&'static str),
}

impl FetchTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Models => "models.json",
            Self::Api => "api.json",
            Self::Provider(id) => id,
        }
    }

    fn url(self) -> String {
        match self {
            Self::Models => normalize::MODELS_URL.to_string(),
            Self::Api => normalize::API_URL.to_string(),
            Self::Provider(id) => normalize::V2_PROVIDER_URL.replace("{id}", id),
        }
    }
}

impl Catalog {
    pub fn builtin() -> Self {
        Self::from_json(BUILTIN_SNAPSHOT).expect("built-in model catalog snapshot is valid")
    }

    pub fn load(config_dir: &Path) -> Result<Self> {
        let path = config_dir.join(CACHE_FILE);
        match fs::read_to_string(&path) {
            Ok(snapshot) => Self::from_json(&snapshot)
                .with_context(|| format!("invalid model catalog at {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::builtin()),
            Err(error) => Err(error)
                .with_context(|| format!("failed to read model catalog at {}", path.display())),
        }
    }

    pub fn lookup(&self, model: &str) -> Option<&ModelMetadata> {
        let key = model.trim();
        if key.is_empty() {
            return None;
        }
        if let Some(index) = self.canonical.get(key) {
            return self.models.get(*index);
        }
        match self.aliases.get(key)? {
            AliasTarget::Unique(index) => self.models.get(*index),
            AliasTarget::Ambiguous => None,
        }
    }

    pub async fn update(
        config_dir: &Path,
        mut on_progress: impl FnMut(CatalogUpdateProgress<'_>),
    ) -> Result<usize> {
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(FETCH_TIMEOUT)
            .user_agent(concat!("letcode/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("failed to build model catalog client")?;

        let mut targets = Vec::with_capacity(2 + normalize::V2_PROVIDERS.len());
        targets.push(FetchTarget::Models);
        targets.push(FetchTarget::Api);
        targets.extend(
            normalize::V2_PROVIDERS
                .iter()
                .copied()
                .map(FetchTarget::Provider),
        );

        let total = targets.len();
        let mut completed = 0usize;
        on_progress(CatalogUpdateProgress {
            completed,
            total,
            item: "models.dev",
        });

        let mut models = None;
        let mut api = None;
        let mut v2 = BTreeMap::new();
        let mut fetches = stream::iter(targets.into_iter().map(|target| {
            let client = client.clone();
            async move {
                let url = target.url();
                let body = fetch(&client, &url).await?;
                Ok::<_, anyhow::Error>((target, body))
            }
        }))
        .buffer_unordered(MAX_CONCURRENT_FETCHES);

        while let Some(result) = fetches.next().await {
            let (target, body) = result?;
            completed += 1;
            on_progress(CatalogUpdateProgress {
                completed,
                total,
                item: target.label(),
            });
            match target {
                FetchTarget::Models => models = Some(body),
                FetchTarget::Api => api = Some(body),
                FetchTarget::Provider(provider) => {
                    v2.insert(provider.to_string(), body);
                }
            }
        }

        let models = models.context("models catalog response missing")?;
        let api = api.context("api catalog response missing")?;
        let retrieved_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| format!("unix:{}", duration.as_secs()))
            .unwrap_or_else(|_| "unknown".to_string());
        let snapshot = normalize::normalize(&models, &api, &v2, retrieved_at)?;
        let model_count = snapshot.models.len();
        let serialized =
            serde_json::to_string_pretty(&snapshot).context("failed to serialize model catalog")?;
        Self::from_json(&serialized).context("invalid downloaded model catalog")?;

        fs::create_dir_all(config_dir).with_context(|| {
            format!(
                "failed to create model catalog directory {}",
                config_dir.display()
            )
        })?;
        let path = config_dir.join(CACHE_FILE);
        let mut temporary = tempfile::NamedTempFile::new_in(config_dir)
            .context("failed to create model catalog temporary file")?;
        use std::io::Write;
        temporary
            .write_all(serialized.as_bytes())
            .context("failed to write model catalog temporary file")?;
        temporary
            .as_file()
            .sync_all()
            .context("failed to sync model catalog temporary file")?;
        temporary
            .persist(&path)
            .map_err(|error| error.error)
            .with_context(|| format!("failed to replace model catalog at {}", path.display()))?;
        Ok(model_count)
    }

    fn from_json(snapshot: &str) -> Result<Self> {
        let snapshot: Snapshot =
            serde_json::from_str(snapshot).context("failed to parse model catalog snapshot")?;
        if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
            bail!(
                "unsupported model catalog schema version {}",
                snapshot.schema_version
            );
        }
        if snapshot.models.is_empty() {
            bail!("model catalog snapshot is empty");
        }

        let mut models = Vec::with_capacity(snapshot.models.len());
        let mut canonical = BTreeMap::new();
        let mut aliases = BTreeMap::new();
        for model in snapshot.models {
            if model.metadata.id.is_empty() || model.metadata.name.is_empty() {
                bail!("model catalog snapshot contains a model without id or name");
            }
            let target = models.len();
            if canonical
                .insert(model.metadata.id.clone(), target)
                .is_some()
            {
                bail!("model catalog snapshot contains duplicate model id");
            }
            for alias in model
                .aliases
                .iter()
                .chain(std::iter::once(&model.metadata.id))
            {
                register_alias(&mut aliases, alias, target);
            }
            models.push(model.metadata);
        }

        Ok(Self {
            models,
            canonical,
            aliases,
        })
    }
}

fn register_alias(index: &mut BTreeMap<String, AliasTarget>, alias: &str, target: usize) {
    if alias.is_empty() {
        return;
    }
    match index.entry(alias.to_string()) {
        Entry::Vacant(entry) => {
            entry.insert(AliasTarget::Unique(target));
        }
        Entry::Occupied(mut entry) => {
            if *entry.get() != AliasTarget::Unique(target) {
                entry.insert(AliasTarget::Ambiguous);
            }
        }
    }
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("failed to fetch {url}"))?
        .error_for_status()
        .with_context(|| format!("model catalog source rejected {url}"))?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_FETCH_BYTES as u64)
    {
        bail!("model catalog source exceeds {MAX_FETCH_BYTES} bytes: {url}");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("failed to read {url}"))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_FETCH_BYTES {
            bail!("model catalog source exceeds {MAX_FETCH_BYTES} bytes: {url}");
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).with_context(|| format!("model catalog source is not UTF-8: {url}"))
}

#[cfg(test)]
#[path = "../../tests/internal/model_runtime/catalog/tests.rs"]
mod tests;
