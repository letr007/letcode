use super::value::{positive_u64, required_non_empty};
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

const DEFAULT_MCP_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolParallelism {
    Parallel,
    Exclusive,
}

#[derive(Debug, Clone, Default)]
pub struct ToolsConfig {
    pub parallelism: IndexMap<String, ToolParallelism>,
}

#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub enabled: bool,
    pub timeout_ms: u64,
    pub transport: McpTransportConfig,
}

#[derive(Debug, Clone)]
pub enum McpTransportConfig {
    Local(McpLocalServerConfig),
    Remote(McpRemoteServerConfig),
}

#[derive(Debug, Clone)]
pub struct McpLocalServerConfig {
    pub command: Vec<String>,
    pub environment: IndexMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct McpRemoteServerConfig {
    pub url: String,
    pub headers: IndexMap<String, String>,
    pub oauth: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawToolsConfig {
    #[serde(default)]
    parallelism: IndexMap<String, ToolParallelism>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawMcpServerConfig {
    #[serde(rename = "type", default)]
    kind: Option<RawMcpServerKind>,
    enabled: Option<bool>,
    timeout: Option<u64>,
    command: Option<Vec<String>>,
    #[serde(default, alias = "env")]
    environment: IndexMap<String, String>,
    url: Option<String>,
    #[serde(default)]
    headers: IndexMap<String, String>,
    oauth: Option<bool>,
    local: Option<RawMcpLocalConfig>,
    remote: Option<RawMcpRemoteConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMcpLocalConfig {
    command: Option<Vec<String>>,
    #[serde(default, alias = "env")]
    environment: IndexMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMcpRemoteConfig {
    url: Option<String>,
    #[serde(default)]
    headers: IndexMap<String, String>,
    oauth: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum RawMcpServerKind {
    Local,
    Remote,
}

pub(super) fn build_tools_config(raw: RawToolsConfig) -> Result<ToolsConfig> {
    let parallelism = raw
        .parallelism
        .into_iter()
        .map(|(name, mode)| {
            let name = validate_identifier("tools.parallelism key", &name)?.to_string();
            Ok((name, mode))
        })
        .collect::<Result<IndexMap<_, _>>>()?;
    Ok(ToolsConfig { parallelism })
}

pub(super) fn build_mcp_server_config(
    name: &str,
    raw: RawMcpServerConfig,
) -> Result<(String, McpServerConfig)> {
    let name = validate_identifier("mcp server key", name)?.to_string();
    let enabled = raw.enabled.unwrap_or(true);
    let timeout_ms = positive_u64(
        &format!("mcp.{name}.timeout"),
        raw.timeout.unwrap_or(DEFAULT_MCP_TIMEOUT_MS),
    )?;
    let RawMcpServerConfig {
        kind,
        command,
        environment,
        url,
        headers,
        oauth,
        local,
        remote,
        ..
    } = raw;
    if local.is_some() && remote.is_some() {
        bail!("mcp.{name} must set exactly one of local or remote");
    }
    let nested_local = local.is_some();
    let nested_remote = remote.is_some();
    if (nested_local || nested_remote)
        && (command.is_some()
            || !environment.is_empty()
            || url.is_some()
            || !headers.is_empty()
            || oauth.is_some())
    {
        bail!("mcp.{name} cannot mix a local/remote table with top-level transport fields");
    }
    let kind = match (kind, nested_local, nested_remote) {
        (Some(RawMcpServerKind::Local), false, true)
        | (Some(RawMcpServerKind::Remote), true, false) => {
            bail!("mcp.{name}.type does not match its local/remote table");
        }
        (Some(kind), _, _) => kind,
        (None, true, false) => RawMcpServerKind::Local,
        (None, false, true) => RawMcpServerKind::Remote,
        (None, false, false) => {
            bail!("mcp.{name}.type is required when local or remote table is absent");
        }
        (None, true, true) => unreachable!("both nested tables were rejected above"),
    };

    let transport = match kind {
        RawMcpServerKind::Local => {
            if !nested_local && (url.is_some() || !headers.is_empty() || oauth.is_some()) {
                bail!("mcp.{name} local server must not set remote-only fields");
            }
            let (command, environment) = match local {
                Some(local) => (local.command, local.environment),
                None => (command, environment),
            };
            let command = command
                .ok_or_else(|| anyhow!("mcp.{name}.command is required for local servers"))?;
            if command.is_empty() {
                bail!("mcp.{name}.command cannot be empty");
            }
            let command = command
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    required_non_empty(&format!("mcp.{name}.command[{index}]"), value)
                })
                .collect::<Result<Vec<_>>>()?;
            McpTransportConfig::Local(McpLocalServerConfig {
                command,
                environment,
            })
        }
        RawMcpServerKind::Remote => {
            if !nested_remote && (command.is_some() || !environment.is_empty()) {
                bail!("mcp.{name} remote server must not set local-only fields");
            }
            let (url, headers, oauth) = match remote {
                Some(remote) => (remote.url, remote.headers, remote.oauth),
                None => (url, headers, oauth),
            };
            let url = required_non_empty(
                &format!("mcp.{name}.url"),
                url.ok_or_else(|| anyhow!("mcp.{name}.url is required for remote servers"))?,
            )?;
            if oauth.unwrap_or(false) {
                bail!(
                    "mcp.{name}.oauth is enabled, but remote MCP OAuth is not supported yet; set oauth = false and provide headers"
                );
            }
            McpTransportConfig::Remote(McpRemoteServerConfig {
                url,
                headers,
                oauth: false,
            })
        }
    };

    Ok((
        name,
        McpServerConfig {
            enabled,
            timeout_ms,
            transport,
        },
    ))
}

fn validate_identifier<'a>(label: &str, value: &'a str) -> Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        bail!("{} cannot be empty", label);
    }
    if trimmed != value {
        bail!("{} must not have leading or trailing whitespace", label);
    }
    Ok(value)
}
