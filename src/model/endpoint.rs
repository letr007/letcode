use super::{ProtocolId, RuntimeConfigError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEndpointOverride {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEndpoints {
    pub base_url: String,
    #[serde(default)]
    pub responses: RuntimeEndpointOverride,
    #[serde(default)]
    pub completions: RuntimeEndpointOverride,
    #[serde(default)]
    pub anthropic: RuntimeEndpointOverride,
    #[serde(default)]
    pub google: RuntimeEndpointOverride,
    #[serde(default, alias = "reviewer")]
    pub jev: RuntimeEndpointOverride,
}

/// Drops a version segment both name so `/v1` and `/v1beta` resolve to one URL.
fn join_versioned_path(base: &str, path: &str) -> String {
    let base_last = base.rsplit('/').next().unwrap_or_default();
    let path_first = path.split('/').next().unwrap_or_default();
    if !base_last.is_empty() && base_last == path_first {
        let rest = &path[path_first.len()..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        return format!("{base}/{rest}");
    }
    format!("{base}/{path}")
}

impl RuntimeEndpoints {
    pub fn endpoint_for(
        &self,
        protocol: &ProtocolId,
        adapter_path: &str,
    ) -> Result<(String, BTreeMap<String, String>), RuntimeConfigError> {
        let base_url =
            reqwest::Url::parse(&self.base_url).map_err(|_| RuntimeConfigError::InvalidValue {
                field: "endpoints.base_url".into(),
                reason: "must be an absolute URL without query parameters".into(),
            })?;
        if base_url.query().is_some() || base_url.fragment().is_some() {
            return Err(RuntimeConfigError::InvalidValue {
                field: "endpoints.base_url".into(),
                reason: "must not contain query parameters or fragments".into(),
            });
        }
        let adapter_path = adapter_path.trim();
        if adapter_path.is_empty() {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("endpoints.{}.path", protocol),
                reason: "adapter default path must not be empty".into(),
            });
        }
        let override_config = match protocol.as_str() {
            "responses" => &self.responses,
            "completions" => &self.completions,
            "anthropic" => &self.anthropic,
            "google" => &self.google,
            "jev" => &self.jev,
            _ => {
                return Err(RuntimeConfigError::UnknownProtocol(protocol.to_string()));
            }
        };
        let path = override_config.path.as_deref().unwrap_or(adapter_path);
        if path.trim().is_empty() {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("endpoints.{}.path", protocol),
                reason: "must not be empty".into(),
            });
        }
        let base = self.base_url.trim_end_matches('/');
        let trimmed_path = path.trim_start_matches('/');
        let value = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_owned()
        } else if base.ends_with("/v1") && trimmed_path.starts_with("v1beta/") {
            // A base that names the OpenAI-style version root still serves the
            // Gemini versioned paths at the host root.
            format!("{}/{trimmed_path}", base.trim_end_matches("/v1"))
        } else {
            join_versioned_path(base, trimmed_path)
        };
        if value.is_empty() {
            return Err(RuntimeConfigError::InvalidValue {
                field: "endpoints.base_url".into(),
                reason: "must not be empty".into(),
            });
        }
        let url = reqwest::Url::parse(&value).map_err(|_| RuntimeConfigError::InvalidValue {
            field: "endpoints.base_url".into(),
            reason: "must be an absolute URL".into(),
        })?;
        if url.query().is_some() || url.fragment().is_some() {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("endpoints.{}.path", protocol),
                reason: "must not contain query parameters or fragments; use query table".into(),
            });
        }
        if !matches!(url.scheme(), "http" | "https") {
            return Err(RuntimeConfigError::InvalidValue {
                field: "endpoints.base_url".into(),
                reason: "must use http or https".into(),
            });
        }
        for key in override_config.query.keys() {
            if key.trim().is_empty() {
                return Err(RuntimeConfigError::InvalidValue {
                    field: format!("endpoints.{}.query", protocol),
                    reason: "query keys must not be empty".into(),
                });
            }
        }
        Ok((value, override_config.query.clone()))
    }
}
