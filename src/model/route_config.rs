use super::{
    AuthScheme, BindingFlavor, CacheRetention, GenerationSupport, ProtocolId, ProtocolSettings,
    RouteCapabilities, RuntimeAuthConfig, RuntimeEndpoints, adapters,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Approval reviewer backend a provider serves instead of chat turns. The
/// reviewer route selects it; the provider supplies the endpoint, credential
/// and model it is reached with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderReviewerBackend {
    /// Typesafe Jev: one `choice` question per review at `/v1/systemone`.
    Jev,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeTransportConfig {
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default = "default_true")]
    pub no_proxy_loopback: bool,
}

impl Default for RuntimeTransportConfig {
    fn default() -> Self {
        Self {
            connect_timeout_secs: default_connect_timeout_secs(),
            no_proxy_loopback: true,
        }
    }
}

fn default_connect_timeout_secs() -> u64 {
    10
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeCapabilities {
    #[serde(default = "default_true")]
    pub tools: bool,
    #[serde(default)]
    pub parallel_tool_calls: bool,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default)]
    pub input_images: bool,
    #[serde(default)]
    pub input_pdf: bool,
    #[serde(default)]
    pub service_tier: bool,
    #[serde(default)]
    pub generation: RuntimeGenerationConfig,
}

impl Default for RuntimeCapabilities {
    fn default() -> Self {
        Self {
            tools: true,
            parallel_tool_calls: false,
            reasoning: false,
            input_images: false,
            input_pdf: false,
            service_tier: false,
            generation: RuntimeGenerationConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeGenerationConfig {
    #[serde(default = "default_true")]
    pub temperature: bool,
    #[serde(default = "default_true")]
    pub top_p: bool,
    #[serde(default = "default_true")]
    pub max_output_tokens: bool,
    #[serde(default = "default_true")]
    pub stop_sequences: bool,
    #[serde(default = "default_true")]
    pub reasoning: bool,
    #[serde(default = "default_true")]
    pub reasoning_summary: bool,
    #[serde(default = "default_true")]
    pub text_verbosity: bool,
    #[serde(default = "default_true")]
    pub parallel_tool_calls: bool,
    #[serde(default = "default_true")]
    pub service_tier: bool,
}

impl Default for RuntimeGenerationConfig {
    fn default() -> Self {
        Self {
            temperature: true,
            top_p: true,
            max_output_tokens: true,
            stop_sequences: true,
            reasoning: true,
            reasoning_summary: true,
            text_verbosity: true,
            parallel_tool_calls: true,
            service_tier: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RuntimeGenerationDefaults {
    #[serde(default)]
    pub async_tools: Vec<String>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub top_p: Option<f32>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    #[serde(default)]
    pub reasoning_summary: Option<String>,
    #[serde(default)]
    pub text_verbosity: Option<String>,
    #[serde(default)]
    pub parallel_tool_calls: Option<bool>,
    #[serde(default)]
    pub service_tier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RuntimeCacheConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub retention: Option<CacheRetention>,
    #[serde(default)]
    pub namespace: Option<String>,
}

impl From<RuntimeCapabilities> for RouteCapabilities {
    fn from(value: RuntimeCapabilities) -> Self {
        Self {
            tools: value.tools,
            parallel_tool_calls: value.parallel_tool_calls,
            reasoning: value.reasoning,
            input_images: value.input_images,
            input_pdf: value.input_pdf,
            service_tier: value.service_tier,
        }
    }
}

impl RuntimeCapabilities {
    pub fn declared_generation(&self) -> GenerationSupport {
        GenerationSupport {
            temperature: self.generation.temperature,
            top_p: self.generation.top_p,
            max_output_tokens: self.generation.max_output_tokens,
            stop_sequences: self.generation.stop_sequences,
            reasoning: self.reasoning && self.generation.reasoning,
            reasoning_summary: self.reasoning && self.generation.reasoning_summary,
            text_verbosity: self.generation.text_verbosity,
            parallel_tool_calls: self.parallel_tool_calls && self.generation.parallel_tool_calls,
            service_tier: self.service_tier && self.generation.service_tier,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RuntimeModelTransportConfig {
    #[serde(default)]
    pub websocket: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeModelConfig {
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub input_limit: Option<u64>,
    #[serde(default)]
    pub output_limit: Option<u64>,
    #[serde(default)]
    pub output_auto: bool,
    #[serde(default)]
    pub service_tiers: Vec<String>,
    #[serde(default)]
    pub metadata_model: Option<String>,
    #[serde(default)]
    pub metadata_sources: BTreeMap<String, String>,
    #[serde(default)]
    pub effective_input_limit_tokens: Option<u64>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub transport: RuntimeModelTransportConfig,
    #[serde(default)]
    pub capabilities: RuntimeCapabilities,
    #[serde(default)]
    pub generation: RuntimeGenerationDefaults,
    #[serde(default)]
    pub cache: RuntimeCacheConfig,
    #[serde(default)]
    pub protocol_settings: ProtocolSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeProviderConfig {
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub retry: Option<RuntimeRetryConfig>,
    #[serde(default)]
    pub protocol_settings: ProtocolSettings,
    #[serde(default)]
    pub reviewer: Option<ProviderReviewerBackend>,
    #[serde(skip)]
    pub(crate) chatgpt: Option<super::chatgpt::Account>,
    pub auth: RuntimeAuthConfig,
    pub endpoints: RuntimeEndpoints,
    #[serde(default)]
    pub transport: RuntimeTransportConfig,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub models: BTreeMap<String, RuntimeModelConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    pub active_provider: String,
    pub providers: BTreeMap<String, RuntimeProviderConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeRetryConfig {
    pub enabled: bool,
    pub max_attempts: usize,
    pub max_recovery_attempts: usize,
    pub initial_delay_secs: u64,
    pub exponential_backoff: bool,
    pub backoff_multiplier: f32,
    pub jitter_secs: u64,
}

pub(super) fn resolved_model_protocol<'a>(
    provider: &'a RuntimeProviderConfig,
    model: &'a RuntimeModelConfig,
) -> &'a str {
    model
        .protocol
        .as_deref()
        .or(provider.protocol.as_deref())
        .unwrap_or("completions")
}

pub(super) fn effective_protocol_settings(
    provider: &RuntimeProviderConfig,
    model: &RuntimeModelConfig,
) -> ProtocolSettings {
    let mut value = provider.protocol_settings.value.clone();
    value.extend(model.protocol_settings.value.clone());
    ProtocolSettings::new(value)
}

pub(super) fn protocol_variant(
    settings: &ProtocolSettings,
) -> Result<Option<BindingFlavor>, String> {
    let Some(value) = settings.value.get("variant") else {
        return Ok(None);
    };
    let value = value
        .as_str()
        .ok_or_else(|| "must be a string".to_owned())?;
    BindingFlavor::new(value)
        .map(Some)
        .map_err(|error| error.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeConfigError {
    Missing(String),
    InvalidValue {
        field: String,
        reason: String,
    },
    InvalidBinding {
        field: String,
        code: Option<String>,
        detail: Option<String>,
        reason: String,
    },
    UnknownProtocol(String),
    ReservedHeader(String),
}

impl fmt::Display for RuntimeConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(field) => write!(f, "missing required config field: {field}"),
            Self::InvalidValue { field, reason } => write!(f, "invalid {field}: {reason}"),
            Self::InvalidBinding {
                field,
                detail,
                reason,
                ..
            } => match detail.as_deref() {
                Some(detail) if !detail.is_empty() => {
                    write!(f, "invalid {field}: {reason}: {detail}")
                }
                _ => write!(f, "invalid {field}: {reason}"),
            },
            Self::UnknownProtocol(protocol) => write!(f, "unknown protocol: {protocol}"),
            Self::ReservedHeader(header) => {
                write!(f, "reserved header cannot be configured: {header}")
            }
        }
    }
}

impl std::error::Error for RuntimeConfigError {}

impl RuntimeConfig {
    #[cfg(test)]
    pub fn from_toml(value: &str) -> Result<Self, RuntimeConfigError> {
        let document: toml::Value =
            toml::from_str(value).map_err(|error| RuntimeConfigError::InvalidValue {
                field: "config".into(),
                reason: error.to_string(),
            })?;
        let table = document
            .as_table()
            .ok_or_else(|| RuntimeConfigError::InvalidValue {
                field: "config".into(),
                reason: "root must be a table".into(),
            })?;
        let mut runtime_table = toml::map::Map::new();
        let active_provider = table.get("active_provider").cloned().unwrap_or_else(|| {
            table
                .get("providers")
                .and_then(toml::Value::as_table)
                .and_then(|providers| providers.keys().next().cloned())
                .map(toml::Value::String)
                .unwrap_or_else(|| toml::Value::String(String::new()))
        });
        runtime_table.insert("active_provider".into(), active_provider);
        runtime_table.insert(
            "providers".into(),
            table
                .get("providers")
                .cloned()
                .ok_or_else(|| RuntimeConfigError::Missing("providers".into()))?,
        );
        let config: Self = toml::Value::Table(runtime_table)
            .try_into()
            .map_err(|error| RuntimeConfigError::InvalidValue {
                field: "providers".into(),
                reason: error.to_string(),
            })?;
        config.validate()
    }

    pub fn validate(self) -> Result<Self, RuntimeConfigError> {
        if self.providers.is_empty() {
            return Err(RuntimeConfigError::Missing("providers".into()));
        }
        if self.active_provider.trim().is_empty() {
            return Err(RuntimeConfigError::Missing("active_provider".into()));
        }
        self.providers.get(&self.active_provider).ok_or_else(|| {
            RuntimeConfigError::InvalidValue {
                field: "active_provider".into(),
                reason: "provider is not configured".into(),
            }
        })?;
        for (provider_name, provider) in &self.providers {
            validate_config_identifier(provider_name).map_err(|reason| {
                RuntimeConfigError::InvalidValue {
                    field: format!("providers.{provider_name}"),
                    reason,
                }
            })?;
            validate_auth(provider_name, &provider.auth)?;
            if provider.reviewer == Some(ProviderReviewerBackend::Jev) {
                if !matches!(provider.auth.scheme, AuthScheme::Bearer) {
                    // The Jev request builder sends a Bearer token, so any other
                    // scheme would reach the endpoint with a credential the
                    // provider did not declare.
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.auth"),
                        reason: "the jev reviewer authenticates with a Bearer token; set auth.type = \"bearer\"".into(),
                    });
                }
                let protocol_id = ProtocolId::new("jev").expect("valid protocol identifier");
                let adapter_path = adapters::default_endpoint_path(protocol_id.as_str())
                    .ok_or_else(|| RuntimeConfigError::UnknownProtocol(protocol_id.to_string()))?;
                provider
                    .endpoints
                    .endpoint_for(&protocol_id, adapter_path)?;
            }
            if matches!(provider.auth.scheme, AuthScheme::Header) {
                let name = provider.auth.name.as_deref().unwrap_or_default();
                if provider
                    .headers
                    .keys()
                    .any(|key| key.eq_ignore_ascii_case(name))
                    || is_reserved_header(name) && !name.eq_ignore_ascii_case("x-api-key")
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.auth.name"),
                        reason: "collides with configured or reserved header".into(),
                    });
                }
            }
            if matches!(provider.auth.scheme, AuthScheme::Query) {
                let name = provider.auth.name.as_deref().unwrap_or_default();
                if provider
                    .query
                    .keys()
                    .any(|key| key.eq_ignore_ascii_case(name))
                    || ["authorization", "access_token", "model", "stream"]
                        .iter()
                        .any(|key| key.eq_ignore_ascii_case(name))
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.auth.name"),
                        reason: "collides with configured or reserved query".into(),
                    });
                }
            }
            validate_map(provider_name, "headers", &provider.headers)?;
            validate_map(provider_name, "query", &provider.query)?;
            validate_reserved_headers(provider_name, &provider.headers)?;
            validate_reserved_query(provider_name, &provider.query, &provider.auth)?;
            if provider.models.is_empty() {
                return Err(RuntimeConfigError::Missing(format!(
                    "providers.{provider_name}.models"
                )));
            }
            if let Some(retry) = &provider.retry {
                retry
                    .validate(&format!("providers.{provider_name}.retry"))
                    .map_err(|error| RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.retry"),
                        reason: error.to_string(),
                    })?;
            }
            if provider.transport.connect_timeout_secs == 0 {
                return Err(RuntimeConfigError::InvalidValue {
                    field: format!("providers.{provider_name}.transport.connect_timeout_secs"),
                    reason: "must be greater than zero".into(),
                });
            }
            if let Some(default_model) = provider.default_model.as_deref() {
                if default_model.trim().is_empty() {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.default_model"),
                        reason: "must not be empty".into(),
                    });
                }
                if !provider.models.contains_key(default_model) {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.default_model"),
                        reason: "model is not configured".into(),
                    });
                }
            }
            for (model_name, model) in &provider.models {
                let protocol = resolved_model_protocol(provider, model);
                let settings = effective_protocol_settings(provider, model);
                protocol_variant(&settings).map_err(|reason| RuntimeConfigError::InvalidValue {
                    field: format!(
                        "providers.{provider_name}.models.{model_name}.protocol_settings.variant"
                    ),
                    reason,
                })?;
                if model.effective_input_limit_tokens == Some(0) {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{provider_name}.models.{model_name}.effective_input_limit_tokens"
                        ),
                        reason: "must be greater than 0".into(),
                    });
                }
                if (model.generation.reasoning_effort.is_some()
                    || !model.generation.reasoning_efforts.is_empty())
                    && !model.capabilities.reasoning
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{provider_name}.models.{model_name}.generation.reasoning_effort"
                        ),
                        reason: "requires reasoning capabilities".into(),
                    });
                }
                let protocol_id = ProtocolId::new(protocol)
                    .map_err(|_| RuntimeConfigError::UnknownProtocol(protocol.to_owned()))?;
                let adapter_path = adapters::default_endpoint_path(protocol_id.as_str())
                    .ok_or_else(|| RuntimeConfigError::UnknownProtocol(protocol_id.to_string()))?;
                let (_endpoint, endpoint_query) = provider
                    .endpoints
                    .endpoint_for(&protocol_id, adapter_path)?;
                validate_reserved_query(provider_name, &endpoint_query, &provider.auth)?;
                if matches!(provider.auth.scheme, AuthScheme::Query)
                    && endpoint_query.keys().any(|key| {
                        key.eq_ignore_ascii_case(provider.auth.name.as_deref().unwrap_or_default())
                    })
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.auth.name"),
                        reason: "collides with endpoint query".into(),
                    });
                }
                validate_generation_defaults(provider_name, model_name, protocol, model)?;
                if endpoint_query
                    .keys()
                    .any(|key| provider.query.contains_key(key))
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.models.{model_name}.query"),
                        reason: "endpoint query conflicts with provider query".into(),
                    });
                }
                validate_config_identifier(model_name).map_err(|reason| {
                    RuntimeConfigError::InvalidValue {
                        field: format!("providers.{provider_name}.models.{model_name}"),
                        reason,
                    }
                })?;
                if model
                    .model_override
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{provider_name}.models.{model_name}.model_override"
                        ),
                        reason: "must not be empty".into(),
                    });
                }

                if model.cache.enabled
                    && model.cache.namespace.as_deref().is_some_and(|value| {
                        value.trim().is_empty()
                            || value.len() > 64
                            || value.chars().any(char::is_control)
                    })
                {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{provider_name}.models.{model_name}.cache.namespace"
                        ),
                        reason:
                            "must be non-empty, at most 64 bytes, and contain no control characters"
                                .into(),
                    });
                }
                if !model.cache.enabled && model.cache.retention.is_some() {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{provider_name}.models.{model_name}.cache.retention"
                        ),
                        reason: "requires enabled = true".into(),
                    });
                }
                if model.cache.retention.is_some() && protocol != "responses" {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{provider_name}.models.{model_name}.cache.retention"
                        ),
                        reason: "is only supported for responses protocol".into(),
                    });
                }
            }
        }
        Ok(self)
    }
}

fn validate_auth(provider: &str, auth: &RuntimeAuthConfig) -> Result<(), RuntimeConfigError> {
    if matches!(auth.scheme, AuthScheme::None) {
        if auth.credential.is_some() || auth.credential_env.is_some() {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("providers.{provider}.auth"),
                reason: "none auth must not configure credentials".into(),
            });
        }
        return Ok(());
    }
    if matches!(auth.scheme, AuthScheme::Header | AuthScheme::Query)
        && auth.name.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(RuntimeConfigError::Missing(format!(
            "providers.{provider}.auth.name"
        )));
    }
    if let Some(name) = auth.name.as_deref() {
        match auth.scheme {
            AuthScheme::Header
                if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() =>
            {
                return Err(RuntimeConfigError::InvalidValue {
                    field: format!("providers.{provider}.auth.name"),
                    reason: "must be a valid header name".into(),
                });
            }
            AuthScheme::Query if !is_safe_query_key(name) => {
                return Err(RuntimeConfigError::InvalidValue {
                    field: format!("providers.{provider}.auth.name"),
                    reason: "must be a safe query key".into(),
                });
            }
            _ => {}
        }
    }
    if let Some(credential) = auth.credential.as_deref()
        && (credential.contains('\n') || credential.contains('\r'))
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: format!("providers.{provider}.auth.credential"),
            reason: "must not contain newlines".into(),
        });
    }
    if let Some(name) = &auth.credential_env {
        validate_config_identifier(name).map_err(|reason| RuntimeConfigError::InvalidValue {
            field: format!("providers.{provider}.auth.credential_env"),
            reason,
        })?;
    }
    Ok(())
}

fn validate_generation_defaults(
    provider: &str,
    model: &str,
    protocol: &str,
    config: &RuntimeModelConfig,
) -> Result<(), RuntimeConfigError> {
    let path = |field: &str| format!("providers.{provider}.models.{model}.generation.{field}");
    if !config.generation.async_tools.is_empty() {
        if protocol != "responses" {
            return Err(RuntimeConfigError::InvalidValue {
                field: path("async_tools"),
                reason: "is only supported with the responses protocol".into(),
            });
        }
        if !config.capabilities.tools {
            return Err(RuntimeConfigError::InvalidValue {
                field: path("async_tools"),
                reason: "requires capabilities.tools = true".into(),
            });
        }
        let mut seen = BTreeSet::new();
        for tool in &config.generation.async_tools {
            if tool.trim().is_empty() {
                return Err(RuntimeConfigError::InvalidValue {
                    field: path("async_tools"),
                    reason: "entries must not be empty".into(),
                });
            }
            if !seen.insert(tool) {
                return Err(RuntimeConfigError::InvalidValue {
                    field: path("async_tools"),
                    reason: "must not contain duplicate tool names".into(),
                });
            }
        }
    }
    if let Some(value) = config.generation.temperature
        && (!value.is_finite() || !(0.0..=2.0).contains(&value))
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: path("temperature"),
            reason: "must be between 0 and 2".into(),
        });
    }
    if let Some(value) = config.generation.top_p
        && (!value.is_finite() || !(0.0..=1.0).contains(&value))
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: path("top_p"),
            reason: "must be between 0 and 1".into(),
        });
    }
    if let Some(value) = config.generation.max_output_tokens
        && (value == 0 || value > u32::MAX as u64)
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: path("max_output_tokens"),
            reason: "must be between 1 and u32::MAX".into(),
        });
    }
    if config.generation.reasoning_effort.is_some()
        || !config.generation.reasoning_efforts.is_empty()
    {
        if !config.capabilities.reasoning {
            return Err(RuntimeConfigError::InvalidValue {
                field: path("reasoning_effort"),
                reason: "requires reasoning capabilities".into(),
            });
        }
        let valid_effort = |value: &str| {
            !value.trim().is_empty()
                && value.len() <= 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        };
        let mut seen = std::collections::BTreeSet::new();
        for value in &config.generation.reasoning_efforts {
            if !valid_effort(value) {
                return Err(RuntimeConfigError::InvalidValue {
                    field: path("reasoning_efforts"),
                    reason: "must contain valid reasoning identifiers".into(),
                });
            }
            if !seen.insert(value) {
                return Err(RuntimeConfigError::InvalidValue {
                    field: path("reasoning_efforts"),
                    reason: "must not contain duplicate efforts".into(),
                });
            }
        }
        if let Some(default_effort) = &config.generation.reasoning_effort
            && !valid_effort(default_effort)
        {
            return Err(RuntimeConfigError::InvalidValue {
                field: path("reasoning_effort"),
                reason: "must be a valid reasoning identifier".into(),
            });
        }
        if let Some(default_effort) = &config.generation.reasoning_effort
            && !config.generation.reasoning_efforts.is_empty()
            && !config.generation.reasoning_efforts.contains(default_effort)
        {
            return Err(RuntimeConfigError::InvalidValue {
                field: path("reasoning_efforts"),
                reason: "must include the configured reasoning_effort".into(),
            });
        }
    }
    if let Some(value) = config.generation.reasoning_summary.as_deref()
        && !matches!(value, "auto" | "concise" | "detailed")
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: path("reasoning_summary"),
            reason: "must be auto, concise, or detailed".into(),
        });
    }
    if let Some(value) = config.generation.text_verbosity.as_deref()
        && !matches!(value, "low" | "medium" | "high")
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: path("text_verbosity"),
            reason: "must be low, medium, or high".into(),
        });
    }
    if config.generation.parallel_tool_calls == Some(true)
        && !config.capabilities.parallel_tool_calls
    {
        return Err(RuntimeConfigError::InvalidValue {
            field: path("parallel_tool_calls"),
            reason: "requires parallel tool-call capabilities".into(),
        });
    }
    Ok(())
}

pub(super) const CONFIG_ID_LIMIT: usize = 128;

pub(super) fn config_id_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

pub(crate) fn validate_config_identifier(value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > CONFIG_ID_LIMIT || !value.chars().all(config_id_char) {
        return Err("must be 1-128 ASCII letters, digits, '-', '_', or '.'".into());
    }
    Ok(())
}

fn validate_map(
    provider: &str,
    kind: &str,
    values: &BTreeMap<String, String>,
) -> Result<(), RuntimeConfigError> {
    for (key, value) in values {
        if kind == "headers" && reqwest::header::HeaderName::from_bytes(key.as_bytes()).is_err() {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("providers.{provider}.{kind}.{key}"),
                reason: "must be a valid header name".into(),
            });
        }
        if key.trim().is_empty() || value.contains('\n') || value.contains('\r') {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("providers.{provider}.{kind}.{key}"),
                reason: "must not be empty or contain newlines".into(),
            });
        }
    }
    Ok(())
}

pub(super) fn is_safe_query_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

pub(super) fn is_reserved_header(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "authorization"
            | "x-api-key"
            | "content-type"
            | "content-length"
            | "host"
            | "accept"
            | "anthropic-version"
            | "anthropic-beta"
    )
}

fn validate_reserved_headers(
    _provider: &str,
    headers: &BTreeMap<String, String>,
) -> Result<(), RuntimeConfigError> {
    for key in headers.keys() {
        if is_reserved_header(key) {
            return Err(RuntimeConfigError::ReservedHeader(key.to_ascii_lowercase()));
        }
    }
    Ok(())
}

fn validate_reserved_query(
    provider: &str,
    query: &BTreeMap<String, String>,
    auth: &RuntimeAuthConfig,
) -> Result<(), RuntimeConfigError> {
    for key in query.keys() {
        let key_lower = key.to_ascii_lowercase();
        if matches!(
            key_lower.as_str(),
            "authorization" | "api_key" | "access_token" | "model" | "stream"
        ) || (matches!(auth.scheme, AuthScheme::Query) && key_lower == "key")
        {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("providers.{provider}.query.{key}"),
                reason: "conflicts with a reserved request query parameter".into(),
            });
        }
    }
    Ok(())
}
