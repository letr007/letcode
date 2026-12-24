use super::{DEFAULT_MEMORY_ENABLED, DEFAULT_MEMORY_PROJECT_LIMIT, DEFAULT_MEMORY_USER_LIMIT};
use anyhow::{Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryConfig {
    pub enabled: bool,
    pub user_limit: usize,
    pub project_limit: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_MEMORY_ENABLED,
            user_limit: DEFAULT_MEMORY_USER_LIMIT,
            project_limit: DEFAULT_MEMORY_PROJECT_LIMIT,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawMemoryConfig {
    enabled: Option<bool>,
    user_limit: Option<usize>,
    project_limit: Option<usize>,
}

pub(super) fn build_memory_config(raw: RawMemoryConfig) -> Result<MemoryConfig> {
    let defaults = MemoryConfig::default();
    let user_limit = raw.user_limit.unwrap_or(defaults.user_limit);
    if user_limit == 0 {
        bail!("memory.user_limit must be at least 1");
    }
    let project_limit = raw.project_limit.unwrap_or(defaults.project_limit);
    if project_limit == 0 {
        bail!("memory.project_limit must be at least 1");
    }
    Ok(MemoryConfig {
        enabled: raw.enabled.unwrap_or(defaults.enabled),
        user_limit,
        project_limit,
    })
}
