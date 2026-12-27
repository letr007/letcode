use super::agents::{
    RawAgentsConfig, RawSubagentsConfig, apply_reviewer_backend, build_agents_config,
    build_subagents_config,
};
use super::fake::{RawFakeConfig, build_fake_config};
use super::global::{RawGlobalConfig, build_global_config};
use super::memory::{RawMemoryConfig, build_memory_config};
use super::model::resolve_catalog;
use super::permissions::{RawPermissionsConfig, build_permissions_config};
use super::server::{RawServerConfig, build_server_config};
use super::tools::{
    RawMcpServerConfig, RawToolsConfig, build_mcp_server_config, build_tools_config,
};
use super::{AppConfig, acquire_config_lock, persistence, replace_file, resolve_config_target};
use crate::model::ModelProviderSettings;
use anyhow::{Context, Result, anyhow, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const DEFAULT_CONFIG_HOME_RELATIVE_PATH: &str = ".config/letcode/letcode.toml";

/// Editor directive (Taplo, Even Better TOML, Zed) naming the published
/// configuration schema. letcode itself ignores the comment.
pub(super) const CONFIG_SCHEMA_COMMENT: &str =
    "#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawAppConfig {
    config_version: u32,
    #[serde(default)]
    active_provider: Option<String>,
    #[serde(default)]
    global: Option<RawGlobalConfig>,
    #[serde(default)]
    agents: Option<RawAgentsConfig>,
    #[serde(default)]
    subagents: Option<RawSubagentsConfig>,
    #[serde(default)]
    permissions: Option<RawPermissionsConfig>,
    #[serde(default)]
    tools: Option<RawToolsConfig>,
    #[serde(default)]
    mcp: IndexMap<String, RawMcpServerConfig>,
    #[serde(default)]
    pub(super) providers: IndexMap<String, ModelProviderSettings>,
    #[serde(default)]
    fake: Option<RawFakeConfig>,
    #[serde(default)]
    server: Option<RawServerConfig>,
    #[serde(default)]
    memory: Option<RawMemoryConfig>,
}

pub(super) fn parse(config_path: &Path, config_text: &str) -> Result<AppConfig> {
    let config_path = config_path.to_path_buf();
    let mut raw: RawAppConfig = toml::from_str(config_text)
        .with_context(|| format!("failed to parse config file {}", config_path.display()))?;
    if raw.config_version != 1 {
        bail!("config_version must be 1, found {}", raw.config_version);
    }
    let config_dir = config_dir_of(&config_path);
    apply_reviewer_backend(raw.agents.as_ref(), &mut raw.providers)?;
    let global = build_global_config(&config_dir, raw.global.unwrap_or_default())?;
    let resolved_catalog = resolve_catalog(
        &config_dir,
        raw.active_provider,
        raw.providers,
        &global.retry,
    )?;
    let active_provider = resolved_catalog.active_provider.clone();
    let providers = resolved_catalog.provider_configs()?;

    let permissions = build_permissions_config(raw.permissions.unwrap_or_default())?;
    let tools = build_tools_config(raw.tools.unwrap_or_default())?;
    let fake = build_fake_config(raw.fake.unwrap_or_default())?;
    let server = build_server_config(raw.server.unwrap_or_default())?;
    let memory = build_memory_config(raw.memory.unwrap_or_default())?;
    let agents = build_agents_config(raw.agents.unwrap_or_default(), &providers)?;
    let subagents = build_subagents_config(raw.subagents.unwrap_or_default())?;
    let mcp = raw
        .mcp
        .into_iter()
        .map(|(name, server)| build_mcp_server_config(&name, server))
        .collect::<Result<IndexMap<_, _>>>()?;

    Ok(AppConfig {
        revision: persistence::config_revision(config_text),
        config_path,
        config_dir,
        active_provider,
        global,
        agents,
        subagents,
        permissions,
        tools,
        mcp,
        providers,
        runtime_catalog: resolved_catalog,
        fake,
        server,
        memory,
    })
}

pub(crate) fn initialize_config(
    path: &Path,
    base_url: &str,
    api_key: &str,
    model: &str,
) -> Result<()> {
    if base_url.trim().is_empty() {
        bail!("Base URL cannot be empty");
    }
    if api_key.trim().is_empty() {
        bail!("API key cannot be empty");
    }
    if model.trim().is_empty() {
        bail!("Model cannot be empty");
    }
    if fs::symlink_metadata(path).is_ok() {
        bail!("configuration file already exists: {}", path.display());
    }

    let mut config_text = String::new();
    config_text.push_str(CONFIG_SCHEMA_COMMENT);
    config_text.push_str(
        "\n\nconfig_version = 1\nactive_provider = \"default\"\n\n[providers.default]\nbase_url = ",
    );
    config_text.push_str(&toml_string(base_url));
    config_text.push('\n');
    config_text.push_str("api_key = ");
    config_text.push_str(&toml_string(api_key));
    config_text.push('\n');
    config_text.push_str("model = ");
    config_text.push_str(&toml_string(model));
    config_text.push('\n');

    install_initial_config(path, &config_text)
}

pub(crate) fn initialize_chatgpt(path: &Path, account: &str, model: &str) -> Result<()> {
    let mut doc = toml_edit::DocumentMut::new();
    doc["config_version"] = toml_edit::value(1);
    doc["active_provider"] = toml_edit::value("chatgpt");
    add_chatgpt_provider(&mut doc, account, model)?;
    install_initial_config(path, &format!("{CONFIG_SCHEMA_COMMENT}\n\n{doc}"))
}

pub(crate) fn add_chatgpt_provider(
    doc: &mut toml_edit::DocumentMut,
    account: &str,
    model: &str,
) -> Result<String> {
    if model.trim().is_empty() {
        bail!("Model cannot be empty")
    }
    let provider = doc.get("providers");
    let mut name = "chatgpt".to_string();
    let mut n = 2;
    while provider.is_some_and(|table| table.get(&name).is_some()) {
        name = format!("chatgpt-{n}");
        n += 1;
    }
    let remote = crate::model::provider_models::RemoteModel {
        id: model.into(),
        display_name: None,
    };
    let key = remote.config_key(&mut Default::default());
    let mut table = toml_edit::Table::new();
    table["protocol"] = toml_edit::value("responses");
    table["base_url"] = toml_edit::value(crate::model::chatgpt::API);
    table["model"] = toml_edit::value(&key);
    table["auth"]["type"] = toml_edit::value("openai-oauth");
    table["auth"]["account"] = toml_edit::value(account);
    if key != model {
        table["models"][&key]["model_override"] = toml_edit::value(model);
    }
    super::set_config_item(doc, &["providers", &name], toml_edit::Item::Table(table))?;
    Ok(name)
}

fn install_initial_config(path: &Path, config_text: &str) -> Result<()> {
    AppConfig::load_from_str_at_path(path, config_text)
        .context("generated setup configuration is invalid")?;

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create config directory {}", parent.display()))?;
    let config_target = resolve_config_target(path)?;
    let _lock = acquire_config_lock(&config_target)?;
    if fs::symlink_metadata(path).is_ok() {
        bail!(
            "configuration file was created while setting up: {}",
            path.display()
        );
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temp_path = parent.join(format!(
        ".{}.{}.{}.setup.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("letcode.toml"),
        std::process::id(),
        stamp
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(&temp_path)
        .with_context(|| format!("failed to create temporary config {}", temp_path.display()))?;
    let write_result = (|| -> Result<()> {
        file.write_all(config_text.as_bytes())
            .with_context(|| format!("failed to write temporary config {}", temp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to sync temporary config {}", temp_path.display()))?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    replace_file(&temp_path, path)
        .with_context(|| format!("failed to install config {}", path.display()))
}

fn toml_string(value: &str) -> String {
    toml::Value::String(value.to_owned()).to_string()
}

pub(crate) fn config_dir_of(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Load-check a config file with the same parser startup and hot-reload use.
/// Never panics; invalid configs return `valid: false` with the error text.
pub fn validate_config_file(path: impl AsRef<Path>) -> ConfigValidationReport {
    let path = path.as_ref();
    let path_display = path.display().to_string();
    match AppConfig::load_from_path(path) {
        Ok(config) => {
            let active_route = config.active_route();
            ConfigValidationReport {
                valid: true,
                path: path_display,
                error: None,
                active_provider: Some(config.active_provider.clone()),
                active_route: Some(active_route.display_name()),
                providers: config.providers.keys().cloned().collect(),
                mcp_servers: config.mcp.keys().cloned().collect(),
                permission_mode: Some(config.permissions.mode.as_str().to_string()),
            }
        }
        Err(error) => ConfigValidationReport {
            valid: false,
            path: path_display,
            error: Some(format!("{error:#}")),
            active_provider: None,
            active_route: None,
            providers: Vec::new(),
            mcp_servers: Vec::new(),
            permission_mode: None,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigValidationReport {
    pub valid: bool,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_route: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
}

pub(super) fn missing_config_message(path: &Path) -> String {
    format!(
        "config file not found: {}\n\nCreate it with at least:\n\n{CONFIG_SCHEMA_COMMENT}\n\nconfig_version = 1\nactive_provider = \"openai\"\n\n[providers.openai]\nbase_url = \"https://api.openai.com/v1\"\napi_key = \"YOUR_API_KEY\"\nmodel = \"gpt-5.5\"\n",
        path.display()
    )
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    // Unix shells set HOME; Windows typically only has USERPROFILE.
    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

pub fn default_config_path() -> Result<PathBuf> {
    let home = home_dir().ok_or_else(|| anyhow!("neither HOME nor USERPROFILE is set"))?;
    Ok(home.join(DEFAULT_CONFIG_HOME_RELATIVE_PATH))
}
