use super::value::required_non_empty;
use super::{
    DEFAULT_SERVER_BIND, DEFAULT_SERVER_PUSH_ENABLED, DEFAULT_SERVER_PUSH_IDLE_DELAY_SECS,
};
use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use std::env;

const MAX_SERVER_PUSH_IDLE_DELAY_SECS: u64 = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub bind: std::net::SocketAddr,
    pub token: Option<String>,
    pub token_env: Option<String>,
    pub public_url: Option<String>,
    pub cors_origins: Vec<String>,
    pub push_enabled: bool,
    pub push_idle_delay_secs: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: DEFAULT_SERVER_BIND
                .parse()
                .expect("default server bind address must be valid"),
            token: None,
            token_env: None,
            public_url: None,
            cors_origins: Vec::new(),
            push_enabled: DEFAULT_SERVER_PUSH_ENABLED,
            push_idle_delay_secs: DEFAULT_SERVER_PUSH_IDLE_DELAY_SECS,
        }
    }
}

impl ServerConfig {
    pub fn resolved_token(&self) -> Result<Option<String>> {
        if let Some(env_name) = &self.token_env {
            match env::var(env_name) {
                Ok(value) => {
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        bail!(
                            "environment variable '{}' from server.token_env is empty",
                            env_name
                        );
                    }
                    return Ok(Some(trimmed.to_string()));
                }
                Err(env::VarError::NotPresent) => return Ok(None),
                Err(env::VarError::NotUnicode(_)) => {
                    bail!(
                        "environment variable '{}' from server.token_env is not valid UTF-8",
                        env_name
                    );
                }
            }
        }
        Ok(self.token.clone())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawServerConfig {
    bind: Option<String>,
    token: Option<String>,
    token_env: Option<String>,
    public_url: Option<String>,
    #[serde(default)]
    cors_origins: Vec<String>,
    push_enabled: Option<bool>,
    push_idle_delay_secs: Option<u64>,
}

pub(super) fn build_server_config(raw: RawServerConfig) -> Result<ServerConfig> {
    let bind_raw = match raw.bind {
        Some(value) => required_non_empty("server.bind", value)?,
        None => DEFAULT_SERVER_BIND.to_string(),
    };
    let bind: std::net::SocketAddr = bind_raw.parse().with_context(|| {
        format!("server.bind '{bind_raw}' must be a valid host:port socket address")
    })?;

    let token = raw
        .token
        .map(|value| required_non_empty("server.token", value))
        .transpose()?;
    let token_env = raw
        .token_env
        .map(|value| required_non_empty("server.token_env", value))
        .transpose()?;
    if token.is_some() && token_env.is_some() {
        bail!("server.token and server.token_env cannot both be set");
    }

    let public_url = raw
        .public_url
        .map(|value| validate_server_http_url("server.public_url", value))
        .transpose()?;

    let mut cors_origins = Vec::with_capacity(raw.cors_origins.len());
    for (index, origin) in raw.cors_origins.into_iter().enumerate() {
        cors_origins.push(validate_server_http_url(
            &format!("server.cors_origins[{index}]"),
            origin,
        )?);
    }

    let push_enabled = raw.push_enabled.unwrap_or(DEFAULT_SERVER_PUSH_ENABLED);
    let push_idle_delay_secs = raw
        .push_idle_delay_secs
        .unwrap_or(DEFAULT_SERVER_PUSH_IDLE_DELAY_SECS);
    if push_idle_delay_secs > MAX_SERVER_PUSH_IDLE_DELAY_SECS {
        bail!(
            "server.push_idle_delay_secs must be at most {}",
            MAX_SERVER_PUSH_IDLE_DELAY_SECS
        );
    }

    Ok(ServerConfig {
        bind,
        token,
        token_env,
        public_url,
        cors_origins,
        push_enabled,
        push_idle_delay_secs,
    })
}

fn validate_server_http_url(label: &str, value: String) -> Result<String> {
    let trimmed = required_non_empty(label, value)?;
    let normalized = trimmed.trim_end_matches('/').to_string();
    let rest = normalized
        .strip_prefix("http://")
        .or_else(|| normalized.strip_prefix("https://"))
        .ok_or_else(|| anyhow!("{label} must start with http:// or https://"))?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        bail!("{label} must include a valid host");
    }
    Ok(normalized)
}
