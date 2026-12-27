use super::value::{positive_u64, positive_usize, required_non_empty};
use super::{DEFAULT_REDACT, DEFAULT_TOOL_TIMEOUT_SECS, RetryConfig};
use crate::model::ModelRetrySettings;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const DEFAULT_SESSIONS_DIR: &str = "sessions";
const DEFAULT_LOG_FILE: &str = "logs/combined.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionArchiveConfig {
    pub(crate) enabled: bool,
    pub(crate) older_than_days: u64,
}

impl Default for SessionArchiveConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            older_than_days: 7,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GlobalConfig {
    pub max_iterations: Option<usize>,
    pub max_tool_calls: Option<usize>,
    pub tool_timeout_secs: Option<u64>,
    pub sessions_dir: PathBuf,
    pub log_file: PathBuf,
    pub submit_while_running: SubmitWhileRunning,
    pub redact: bool,
    pub compaction: CompactionConfig,
    pub retry: RetryConfig,
    pub session_archive: SessionArchiveConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubmitWhileRunning {
    /// Close the active turn at the next tool batch boundary, or at turn end, and run the prompt next.
    #[default]
    Insert,
    /// Keep the prompt queued until the active turn finishes.
    Queue,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompactionConfig {
    /// Tokens to retain at the end of history. When absent, use the selected
    /// model's active input budget.
    pub preserve_recent_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawGlobalConfig {
    max_iterations: Option<usize>,
    max_tool_calls: Option<usize>,
    tool_timeout_secs: Option<u64>,
    sessions_dir: Option<String>,
    log_file: Option<String>,
    submit_while_running: Option<SubmitWhileRunning>,
    redact: Option<bool>,
    compaction: Option<RawCompactionConfig>,
    retry: Option<ModelRetrySettings>,
    session_archive: Option<RawSessionArchiveConfig>,
}

/// Idle session transcripts older than this are archived in the background.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSessionArchiveConfig {
    enabled: Option<bool>,
    older_than_days: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCompactionConfig {
    preserve_recent_tokens: Option<u64>,
}

pub(super) fn build_global_config(
    config_dir: &Path,
    raw_global: RawGlobalConfig,
) -> Result<GlobalConfig> {
    let compaction = build_compaction_config(raw_global.compaction.unwrap_or_default())?;
    Ok(GlobalConfig {
        max_iterations: optional_positive_usize(
            "global.max_iterations",
            raw_global.max_iterations,
        )?,
        max_tool_calls: optional_positive_usize(
            "global.max_tool_calls",
            raw_global.max_tool_calls,
        )?,
        tool_timeout_secs: optional_positive_u64(
            "global.tool_timeout_secs",
            raw_global.tool_timeout_secs,
        )?
        .or(Some(DEFAULT_TOOL_TIMEOUT_SECS)),
        sessions_dir: resolve_relative_path(
            config_dir,
            &required_non_empty(
                "global.sessions_dir",
                raw_global
                    .sessions_dir
                    .unwrap_or_else(|| DEFAULT_SESSIONS_DIR.to_string()),
            )?,
        ),
        log_file: resolve_relative_path(
            config_dir,
            &required_non_empty(
                "global.log_file",
                raw_global
                    .log_file
                    .unwrap_or_else(|| DEFAULT_LOG_FILE.to_string()),
            )?,
        ),
        submit_while_running: raw_global.submit_while_running.unwrap_or_default(),
        redact: raw_global.redact.unwrap_or(DEFAULT_REDACT),
        compaction,
        retry: raw_global.retry.unwrap_or_default().global()?,
        session_archive: build_session_archive_config(
            raw_global.session_archive.unwrap_or_default(),
        )?,
    })
}

pub(crate) fn default_log_file(config_dir: &Path) -> PathBuf {
    resolve_relative_path(config_dir, DEFAULT_LOG_FILE)
}

fn resolve_relative_path(base_dir: &Path, path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        base_dir.join(path)
    }
}

fn optional_positive_usize(label: &str, value: Option<usize>) -> Result<Option<usize>> {
    value.map(|value| positive_usize(label, value)).transpose()
}

fn optional_positive_u64(label: &str, value: Option<u64>) -> Result<Option<u64>> {
    value.map(|value| positive_u64(label, value)).transpose()
}

fn build_session_archive_config(raw: RawSessionArchiveConfig) -> Result<SessionArchiveConfig> {
    let defaults = SessionArchiveConfig::default();
    Ok(SessionArchiveConfig {
        enabled: raw.enabled.unwrap_or(defaults.enabled),
        older_than_days: raw
            .older_than_days
            .map(|days| positive_u64("global.session_archive.older_than_days", days))
            .transpose()?
            .unwrap_or(defaults.older_than_days),
    })
}

fn build_compaction_config(raw: RawCompactionConfig) -> Result<CompactionConfig> {
    Ok(CompactionConfig {
        preserve_recent_tokens: raw.preserve_recent_tokens,
    })
}
