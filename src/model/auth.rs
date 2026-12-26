use super::RuntimeConfigError;
use serde::{Deserialize, Serialize};
use std::{env, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthScheme {
    Bearer,
    OpenaiOauth,
    Header,
    Query,
    None,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeAuthConfig {
    #[serde(rename = "type")]
    pub scheme: AuthScheme,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub credential: Option<String>,
    #[serde(default)]
    pub credential_env: Option<String>,
}

impl fmt::Debug for RuntimeAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeAuthConfig")
            .field("scheme", &self.scheme)
            .field("name", &self.name)
            .field(
                "credential",
                &self.credential.as_ref().map(|_| "<redacted>"),
            )
            .field("credential_env", &self.credential_env)
            .finish()
    }
}

impl RuntimeAuthConfig {
    pub fn credential_value(&self, provider_name: &str) -> String {
        let default_env = format!(
            "{}_API_KEY",
            provider_name
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() {
                        ch.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect::<String>()
        );
        if let Some(name) = self.credential_env.as_deref() {
            return env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_default();
        }
        env::var(default_env)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| self.credential.clone())
            .unwrap_or_default()
    }

    pub(super) fn snapshot(&self, provider_name: &str) -> Result<Self, RuntimeConfigError> {
        if self.scheme == AuthScheme::OpenaiOauth {
            return Ok(self.clone());
        }
        let credential = self.credential_value(provider_name);
        if !matches!(self.scheme, AuthScheme::None) && credential.trim().is_empty() {
            return Err(RuntimeConfigError::Missing(format!(
                "providers.{provider_name}.auth.credential"
            )));
        }
        Ok(Self {
            scheme: self.scheme,
            name: self.name.clone(),
            credential: Some(credential),
            credential_env: None,
        })
    }
}
