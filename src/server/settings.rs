use std::env;
use std::net::SocketAddr;

use crate::configuration::ServerConfig;
use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCliOptions {
    pub bind: Option<String>,
    pub token: Option<String>,
    pub public_url: Option<String>,
    pub open_browser: bool,
    pub web_enabled: bool,
}

pub struct ResolvedServerSettings {
    pub bind: SocketAddr,
    pub token: Option<String>,
    pub public_url: Option<String>,
    pub cors_origins: Vec<String>,
    pub push_enabled: bool,
    pub push_idle_delay_secs: u64,
    pub web_enabled: bool,
    pub open_browser: bool,
}

impl ResolvedServerSettings {
    pub fn resolve(cli: &ServerCliOptions, config: &ServerConfig) -> Result<Self> {
        let bind = if let Some(raw) = &cli.bind {
            raw.parse::<SocketAddr>()
                .with_context(|| format!("invalid --bind socket address '{raw}'"))?
        } else if let Ok(raw) = env::var("LETCODE_SERVER_BIND")
            && !raw.trim().is_empty()
        {
            raw.trim()
                .parse::<SocketAddr>()
                .with_context(|| format!("invalid LETCODE_SERVER_BIND '{raw}'"))?
        } else {
            config.bind
        };

        let token = if let Some(raw) = &cli.token {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                bail!("--token must not be empty");
            }
            Some(trimmed.to_string())
        } else if let Ok(raw) = env::var("LETCODE_SERVER_TOKEN")
            && !raw.trim().is_empty()
        {
            Some(raw.trim().to_string())
        } else {
            config.resolved_token()?
        };

        let public_url = if let Some(raw) = &cli.public_url {
            Some(normalize_public_url(raw, "--public-url")?)
        } else if let Ok(raw) = env::var("LETCODE_SERVER_PUBLIC_URL")
            && !raw.trim().is_empty()
        {
            Some(normalize_public_url(&raw, "LETCODE_SERVER_PUBLIC_URL")?)
        } else {
            config.public_url.clone()
        };

        Ok(Self {
            bind,
            token,
            public_url,
            cors_origins: config.cors_origins.clone(),
            push_enabled: config.push_enabled,
            push_idle_delay_secs: config.push_idle_delay_secs,
            web_enabled: cli.web_enabled,
            open_browser: cli.open_browser,
        })
    }
}

fn normalize_public_url(raw: &str, label: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or_else(|| anyhow::anyhow!("{label} must start with http:// or https://"))?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        bail!("{label} must include a valid host");
    }
    Ok(trimmed.to_string())
}
