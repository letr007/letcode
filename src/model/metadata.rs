use super::{
    AuthScheme, CacheRetention, ProtocolSettings, ProviderReviewerBackend, ResolvedModelRoute,
    ResolvedProvider, ResolvedRuntimeCatalog, RuntimeRetryConfig,
};
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
#[derive(Default)]
pub enum ApiProtocol {
    #[default]
    Responses,
    Completions,
    Anthropic,
    Google,
}

impl ApiProtocol {
    #[cfg(test)]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Completions => "completions",
            Self::Anthropic => "anthropic",
            Self::Google => "google",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderAuthMode {
    ChatGpt,
    ApiKey,
    Bearer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AnthropicThinkingMode {
    #[default]
    Disabled,
    Adaptive,
    Budget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AnthropicThinkingConfig {
    #[serde(default)]
    pub mode: AnthropicThinkingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptCacheRetention {
    InMemory,
    #[serde(rename = "24h")]
    TwentyFourHours,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PromptCacheConfig {
    pub enabled: bool,
    pub retention: Option<PromptCacheRetention>,
    pub namespace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Custom(String),
}

impl ModelReasoningEffort {
    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
            Self::Custom(value) => value,
        }
    }
}

impl Serialize for ModelReasoningEffort {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ModelReasoningEffort {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(Self::from(String::deserialize(deserializer)?))
    }
}

impl From<String> for ModelReasoningEffort {
    fn from(value: String) -> Self {
        match value.as_str() {
            "none" => Self::None,
            "minimal" => Self::Minimal,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::Xhigh,
            "max" => Self::Max,
            _ => Self::Custom(value),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelReasoningSummary {
    Auto,
    Concise,
    Detailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelTextVerbosity {
    Low,
    Medium,
    High,
}

#[derive(Clone, PartialEq)]
pub struct ProviderConfig {
    pub base_url: String,
    pub jev_endpoint: Option<String>,
    pub api_key: String,
    pub auth_mode: ProviderAuthMode,
    pub protocol: ApiProtocol,
    pub default_model: String,
    pub retry: Option<RuntimeRetryConfig>,
    pub reviewer: Option<ProviderReviewerBackend>,
    pub models: IndexMap<String, ModelConfig>,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("base_url", &self.base_url)
            .field("jev_endpoint", &self.jev_endpoint)
            .field("api_key", &"<redacted>")
            .field("auth_mode", &self.auth_mode)
            .field("protocol", &self.protocol)
            .field("default_model", &self.default_model)
            .field("retry", &self.retry)
            .field("reviewer", &self.reviewer)
            .field("models", &self.models)
            .finish()
    }
}

impl ProviderConfig {
    pub(crate) fn has_credentials(&self) -> bool {
        self.auth_mode == ProviderAuthMode::ChatGpt || !self.api_key.trim().is_empty()
    }

    pub fn model_label(&self, model_id: &str) -> String {
        self.models
            .get(model_id)
            .and_then(|model| model.display_name.as_deref())
            .unwrap_or(model_id)
            .to_string()
    }

    pub fn has_model(&self, model_id: &str) -> bool {
        self.models.contains_key(model_id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelConfig {
    pub display_name: Option<String>,
    pub protocol: ApiProtocol,
    pub anthropic_thinking: AnthropicThinkingConfig,
    pub anthropic_betas: Vec<String>,
    pub context_window: Option<u64>,
    pub input_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub output_auto: bool,
    pub effective_input_limit_tokens: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_tools: bool,
    pub supports_input_images: bool,
    pub supports_input_pdf: bool,
    pub supports_reasoning: bool,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub reasoning_efforts: Vec<ModelReasoningEffort>,
    pub reasoning_summary: Option<ModelReasoningSummary>,
    pub text_verbosity: Option<ModelTextVerbosity>,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub prompt_cache: PromptCacheConfig,
    pub parallel_tool_calls: bool,
    pub service_tier: Option<crate::model::service_tier::ServiceTier>,
}

fn parse_reasoning_summary(value: &str) -> Result<ModelReasoningSummary> {
    match value {
        "auto" => Ok(ModelReasoningSummary::Auto),
        "concise" => Ok(ModelReasoningSummary::Concise),
        "detailed" => Ok(ModelReasoningSummary::Detailed),
        other => bail!("unknown reasoning summary '{other}'"),
    }
}

fn parse_text_verbosity(value: &str) -> Result<ModelTextVerbosity> {
    match value {
        "low" => Ok(ModelTextVerbosity::Low),
        "medium" => Ok(ModelTextVerbosity::Medium),
        "high" => Ok(ModelTextVerbosity::High),
        other => bail!("unknown text verbosity '{other}'"),
    }
}

fn runtime_protocol(value: &str) -> Result<ApiProtocol> {
    match value {
        "responses" => Ok(ApiProtocol::Responses),
        "completions" => Ok(ApiProtocol::Completions),
        "anthropic" => Ok(ApiProtocol::Anthropic),
        "google" => Ok(ApiProtocol::Google),
        other => bail!("unknown protocol '{other}'"),
    }
}

fn protocol_setting<T: for<'de> Deserialize<'de>>(
    settings: &ProtocolSettings,
    key: &str,
) -> Result<Option<T>> {
    let Some(value) = settings.value.get(key).cloned() else {
        return Ok(None);
    };
    serde_json::from_value(value)
        .map(Some)
        .map_err(|error| anyhow!("invalid protocol setting {key}: {error}"))
}

fn project_resolved_model_config(model: &ResolvedModelRoute) -> Result<ModelConfig> {
    let protocol = runtime_protocol(model.protocol_id.as_str())?;
    let anthropic_override: Option<AnthropicThinkingConfig> =
        protocol_setting(&model.protocol_settings, "anthropic_thinking")?;
    let anthropic_thinking = anthropic_override.unwrap_or_default();
    let anthropic_betas =
        protocol_setting::<Vec<String>>(&model.protocol_settings, "anthropic_betas")?
            .unwrap_or_default();
    if protocol != ApiProtocol::Anthropic
        && (!anthropic_betas.is_empty()
            || anthropic_thinking.mode != AnthropicThinkingMode::Disabled)
    {
        bail!(
            "providers.{}.models.{}.protocol_settings require anthropic protocol",
            model.provider,
            model.model
        );
    }
    let reasoning_effort = model
        .generation_defaults
        .reasoning_effort
        .clone()
        .map(ModelReasoningEffort::from);
    let reasoning_efforts = if model.generation_defaults.reasoning_efforts.is_empty() {
        let mut efforts = model
            .binding
            .default_reasoning_efforts(&model.model_override)
            .iter()
            .map(|value| ModelReasoningEffort::from(value.to_string()))
            .collect::<Vec<_>>();
        if let Some(effort) = &reasoning_effort
            && !efforts.contains(effort)
        {
            efforts.push(effort.clone());
        }
        efforts
    } else {
        model
            .generation_defaults
            .reasoning_efforts
            .iter()
            .map(|value| ModelReasoningEffort::from(value.to_string()))
            .collect::<Vec<_>>()
    };
    let reasoning_summary = model
        .generation_defaults
        .reasoning_summary
        .as_deref()
        .map(parse_reasoning_summary)
        .transpose()?;
    let text_verbosity = model
        .generation_defaults
        .text_verbosity
        .as_deref()
        .map(parse_text_verbosity)
        .transpose()?;
    if let Some(max_output_tokens) = model.generation_defaults.max_output_tokens
        && max_output_tokens > u32::MAX as u64
    {
        bail!(
            "providers.{}.models.{}.generation.max_output_tokens must be at most {}",
            model.provider,
            model.model,
            u32::MAX
        );
    }
    let retention = model.cache.retention.map(|value| match value {
        CacheRetention::InMemory => PromptCacheRetention::InMemory,
        CacheRetention::TwentyFourHours => PromptCacheRetention::TwentyFourHours,
    });
    let prompt_cache = PromptCacheConfig {
        enabled: model.cache.enabled,
        retention,
        namespace: model.cache.namespace.clone(),
    };
    let reasoning_settable = model.generation.reasoning
        && anthropic_override
            .is_none_or(|thinking| thinking.mode == AnthropicThinkingMode::Adaptive);
    let config = ModelConfig {
        display_name: model.display.clone(),
        protocol,
        anthropic_thinking,
        anthropic_betas,
        context_window: model.context_window,
        input_limit: model.input_limit,
        output_limit: model.output_limit,
        output_auto: model.output_auto,
        effective_input_limit_tokens: model.effective_input_limit_tokens,
        max_output_tokens: model.generation_defaults.max_output_tokens,
        supports_tools: model.capabilities.tools,
        supports_input_images: model.capabilities.input_images,
        supports_input_pdf: model.capabilities.input_pdf,
        supports_reasoning: model.capabilities.reasoning
            && reasoning_settable
            && !reasoning_efforts.is_empty(),
        reasoning_effort,
        reasoning_efforts,
        reasoning_summary,
        text_verbosity,
        temperature: model.generation_defaults.temperature,
        top_p: model.generation_defaults.top_p,
        prompt_cache,
        service_tier: model
            .generation_defaults
            .service_tier
            .as_deref()
            .map(|value| {
                crate::model::service_tier::ServiceTier::parse(value)
                    .ok_or_else(|| anyhow!("invalid generation.service_tier: {value}"))
            })
            .transpose()?,
        parallel_tool_calls: model.capabilities.parallel_tool_calls
            && model
                .generation_defaults
                .parallel_tool_calls
                .unwrap_or(false),
    };
    Ok(config)
}

fn project_provider_config(provider: &ResolvedProvider) -> Result<ProviderConfig> {
    let default_model = provider.default_model.clone();
    let models = provider
        .models
        .iter()
        .map(|(model_name, model)| Ok((model_name.clone(), project_resolved_model_config(model)?)))
        .collect::<Result<IndexMap<_, _>>>()?;
    let protocol = models[&default_model].protocol;
    let api_key = provider.auth.credential.clone().unwrap_or_default();
    let auth_mode = match provider.auth.scheme {
        AuthScheme::OpenaiOauth => ProviderAuthMode::ChatGpt,
        AuthScheme::Header => ProviderAuthMode::ApiKey,
        _ => ProviderAuthMode::Bearer,
    };
    Ok(ProviderConfig {
        base_url: provider.endpoint.clone(),
        jev_endpoint: provider.jev_endpoint.clone(),
        api_key,
        auth_mode,
        protocol,
        default_model,
        retry: provider.retry.clone(),
        reviewer: provider.reviewer,
        models,
    })
}

impl ResolvedRuntimeCatalog {
    pub(crate) fn provider_configs(&self) -> Result<IndexMap<String, ProviderConfig>> {
        self.providers
            .iter()
            .map(|(name, provider)| Ok((name.clone(), project_provider_config(provider)?)))
            .collect()
    }
}
