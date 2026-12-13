use crate::model_runtime::catalog::{Catalog, ModelMetadata};
use crate::model_runtime::{
    CacheRetention, ProtocolSettings, ProviderReviewerBackend, RuntimeAuthConfig,
    RuntimeCacheConfig, RuntimeCapabilities, RuntimeEndpointOverride, RuntimeEndpoints,
    RuntimeGenerationConfig, RuntimeGenerationDefaults, RuntimeModelConfig,
    RuntimeModelTransportConfig, RuntimeTransportConfig, StructuredOutputSupport,
};
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, de};
use std::collections::BTreeMap;

const DEFAULT_OUTPUT_TOKENS: u64 = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutoBool {
    Bool(bool),
    Auto,
}

impl AutoBool {
    fn inherit(value: Option<Self>, base: Option<Self>) -> Option<Self> {
        value.filter(|value| !matches!(value, Self::Auto)).or(base)
    }

    fn resolve(self, official: Option<bool>, fallback: bool) -> bool {
        match self {
            Self::Bool(value) => value,
            Self::Auto => official.unwrap_or(fallback),
        }
    }
}

impl<'de> Deserialize<'de> for AutoBool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AutoBoolVisitor;

        impl de::Visitor<'_> for AutoBoolVisitor {
            type Value = AutoBool;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a boolean or \"auto\"")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<AutoBool, E> {
                Ok(AutoBool::Bool(value))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<AutoBool, E> {
                if value == "auto" {
                    Ok(AutoBool::Auto)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(value), &self))
                }
            }
        }

        deserializer.deserialize_any(AutoBoolVisitor)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GenerationValue<T> {
    Value(T),
    Omit,
    Auto,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for GenerationValue<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        match value.as_str() {
            Some("omit") => return Ok(Self::Omit),
            Some("auto") => return Ok(Self::Auto),
            _ => {}
        }
        value.try_into().map(Self::Value).map_err(de::Error::custom)
    }
}

impl<T> GenerationValue<T> {
    fn resolve(self) -> Option<T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Omit | Self::Auto => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawCapabilities {
    #[serde(default)]
    tools: Option<AutoBool>,
    #[serde(default)]
    parallel_tool_calls: Option<AutoBool>,
    #[serde(default)]
    reasoning: Option<AutoBool>,
    #[serde(default)]
    input_images: Option<AutoBool>,
    #[serde(default)]
    input_pdf: Option<AutoBool>,
    #[serde(default)]
    service_tier: Option<AutoBool>,
    #[serde(default)]
    temperature: Option<AutoBool>,
    #[serde(default)]
    top_p: Option<AutoBool>,
    #[serde(default)]
    max_output_tokens: Option<AutoBool>,
    #[serde(default)]
    stop_sequences: Option<AutoBool>,
    #[serde(default)]
    reasoning_summary: Option<AutoBool>,
    #[serde(default)]
    text_verbosity: Option<AutoBool>,
    #[serde(default)]
    structured_output: Option<StructuredOutputSupport>,
}

impl RawCapabilities {
    fn overlay(self, base: Self) -> Self {
        Self {
            tools: AutoBool::inherit(self.tools, base.tools),
            parallel_tool_calls: AutoBool::inherit(
                self.parallel_tool_calls,
                base.parallel_tool_calls,
            ),
            reasoning: AutoBool::inherit(self.reasoning, base.reasoning),
            input_images: AutoBool::inherit(self.input_images, base.input_images),
            input_pdf: AutoBool::inherit(self.input_pdf, base.input_pdf),
            service_tier: AutoBool::inherit(self.service_tier, base.service_tier),
            temperature: AutoBool::inherit(self.temperature, base.temperature),
            top_p: AutoBool::inherit(self.top_p, base.top_p),
            max_output_tokens: AutoBool::inherit(self.max_output_tokens, base.max_output_tokens),
            stop_sequences: AutoBool::inherit(self.stop_sequences, base.stop_sequences),
            reasoning_summary: AutoBool::inherit(self.reasoning_summary, base.reasoning_summary),
            text_verbosity: AutoBool::inherit(self.text_verbosity, base.text_verbosity),
            structured_output: self.structured_output.or(base.structured_output),
        }
    }

    fn resolve(self, metadata: Option<&ModelMetadata>) -> RuntimeCapabilities {
        let auto = |value: Option<AutoBool>| value.unwrap_or(AutoBool::Auto);
        let official = |field: fn(&ModelMetadata) -> Option<bool>| metadata.and_then(field);
        let generation = RuntimeGenerationConfig {
            temperature: auto(self.temperature)
                .resolve(metadata.and_then(|meta| meta.temperature), true),
            top_p: auto(self.top_p).resolve(metadata.and_then(|meta| meta.top_p), true),
            max_output_tokens: auto(self.max_output_tokens)
                .resolve(metadata.and_then(|meta| meta.output.map(|_| true)), true),
            stop_sequences: auto(self.stop_sequences).resolve(None, true),
            reasoning: auto(self.reasoning).resolve(official(|meta| meta.reasoning), true),
            reasoning_summary: auto(self.reasoning_summary)
                .resolve(official(|meta| meta.reasoning), true),
            text_verbosity: auto(self.text_verbosity).resolve(None, true),
            parallel_tool_calls: auto(self.parallel_tool_calls).resolve(None, true),
            service_tier: auto(self.service_tier)
                .resolve(metadata.map(|meta| !meta.service_tiers.is_empty()), true),
            structured_output: self.structured_output.or_else(|| {
                (official(|meta| meta.structured_output) == Some(true))
                    .then_some(StructuredOutputSupport::JsonSchema)
            }),
        };
        RuntimeCapabilities {
            tools: auto(self.tools).resolve(official(|meta| meta.tools), true),
            parallel_tool_calls: auto(self.parallel_tool_calls).resolve(None, false),
            reasoning: auto(self.reasoning).resolve(official(|meta| meta.reasoning), false),
            input_images: auto(self.input_images)
                .resolve(official(|meta| meta.input_images), false),
            input_pdf: auto(self.input_pdf).resolve(official(|meta| meta.input_pdf), false),
            service_tier: auto(self.service_tier)
                .resolve(metadata.map(|meta| !meta.service_tiers.is_empty()), false),
            structured_output: None,
            generation,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawGeneration {
    #[serde(default)]
    temperature: Option<f32>,
    #[serde(default)]
    top_p: Option<f32>,
    #[serde(default)]
    max_output_tokens: Option<GenerationValue<u64>>,
    #[serde(default)]
    reasoning_effort: Option<GenerationValue<String>>,
    #[serde(default)]
    reasoning_efforts: Option<Vec<String>>,
    #[serde(default)]
    reasoning_summary: Option<String>,
    #[serde(default)]
    text_verbosity: Option<String>,
    #[serde(default)]
    parallel_tool_calls: Option<bool>,
    #[serde(default)]
    service_tier: Option<String>,
}

impl RawGeneration {
    fn overlay(self, base: Self) -> Self {
        Self {
            temperature: self.temperature.or(base.temperature),
            top_p: self.top_p.or(base.top_p),
            max_output_tokens: self
                .max_output_tokens
                .filter(|value| !matches!(value, GenerationValue::Auto))
                .or(base.max_output_tokens),
            reasoning_effort: self
                .reasoning_effort
                .filter(|value| !matches!(value, GenerationValue::Auto))
                .or(base.reasoning_effort),
            reasoning_efforts: self.reasoning_efforts.or(base.reasoning_efforts),
            reasoning_summary: self.reasoning_summary.or(base.reasoning_summary),
            text_verbosity: self.text_verbosity.or(base.text_verbosity),
            parallel_tool_calls: self.parallel_tool_calls.or(base.parallel_tool_calls),
            service_tier: self.service_tier.or(base.service_tier),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawCache {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    retention: Option<CacheRetention>,
    #[serde(default)]
    namespace: Option<String>,
}

impl RawCache {
    fn overlay(self, base: Self) -> Self {
        Self {
            enabled: self.enabled.or(base.enabled),
            retention: self.retention.or(base.retention),
            namespace: self.namespace.or(base.namespace),
        }
    }

    fn resolve(self) -> RuntimeCacheConfig {
        RuntimeCacheConfig {
            enabled: self.enabled.unwrap_or(false),
            retention: self.retention,
            namespace: self.namespace,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawProtocolSettings {
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    completions: Option<toml::Table>,
    #[serde(default)]
    responses: Option<toml::Table>,
    #[serde(default)]
    anthropic: Option<toml::Table>,
    #[serde(default)]
    google: Option<toml::Table>,
    #[serde(default)]
    qwen: Option<toml::Table>,
    #[serde(default)]
    glm: Option<toml::Table>,
}

fn merge_table(target: Option<toml::Table>, source: Option<toml::Table>) -> Option<toml::Table> {
    match (target, source) {
        (None, source) => source,
        (target, None) => target,
        (Some(target), Some(mut source)) => {
            source.extend(target);
            Some(source)
        }
    }
}

impl RawProtocolSettings {
    fn overlay(self, base: Self) -> Self {
        Self {
            variant: self.variant.or(base.variant),
            completions: merge_table(self.completions, base.completions),
            responses: merge_table(self.responses, base.responses),
            anthropic: merge_table(self.anthropic, base.anthropic),
            google: merge_table(self.google, base.google),
            qwen: merge_table(self.qwen, base.qwen),
            glm: merge_table(self.glm, base.glm),
        }
    }

    fn group(&mut self, name: &str) -> Option<&mut toml::Table> {
        match name {
            "completions" => self.completions.as_mut(),
            "responses" => self.responses.as_mut(),
            "anthropic" => self.anthropic.as_mut(),
            "google" => self.google.as_mut(),
            "qwen" => self.qwen.as_mut(),
            "glm" => self.glm.as_mut(),
            _ => None,
        }
    }

    fn resolve(
        mut self,
        path: &str,
        protocol: &str,
        model: &str,
    ) -> Result<(ProtocolSettings, Vec<String>)> {
        let async_tools = self
            .responses
            .as_mut()
            .filter(|_| protocol == "responses")
            .and_then(|table| table.remove("async_tools"))
            .map(|value| {
                value
                    .try_into::<Vec<String>>()
                    .map_err(|error| anyhow!("{path}.responses.async_tools: {error}"))
            })
            .transpose()?
            .unwrap_or_default();
        let registry = crate::model_runtime::ProtocolRegistry::builtins();
        let adapter = registry
            .lookup_str(protocol)
            .map_err(|error| anyhow!("{error}"))?;
        let variant = self
            .variant
            .take()
            .unwrap_or_else(|| adapter.default_variant(model).as_str().to_owned());
        let mut table = self.group(protocol).cloned().unwrap_or_default();
        if protocol == "completions"
            && let Some(specialized) = self.group(&variant)
        {
            table.extend(specialized.clone());
        }
        table.insert("variant".to_owned(), toml::Value::String(variant));
        Ok((
            ProtocolSettings::new(toml::Value::Table(table)),
            async_tools,
        ))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawAuth {
    #[serde(rename = "type", default)]
    scheme: Option<crate::model_runtime::AuthScheme>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default)]
    credential_env: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawEndpoints {
    base_url: Option<String>,
    #[serde(default)]
    responses: RuntimeEndpointOverride,
    #[serde(default)]
    completions: RuntimeEndpointOverride,
    #[serde(default)]
    anthropic: RuntimeEndpointOverride,
    #[serde(default)]
    google: RuntimeEndpointOverride,
    #[serde(default)]
    jev: RuntimeEndpointOverride,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawModelConfig {
    #[serde(default)]
    display: Option<String>,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default)]
    input_limit: Option<u64>,
    #[serde(default)]
    output_limit: Option<u64>,
    #[serde(default)]
    effective_input_limit_tokens: Option<u64>,
    #[serde(default)]
    metadata_model: Option<String>,
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    model_override: Option<String>,
    #[serde(default)]
    transport: RuntimeModelTransportConfig,
    #[serde(default)]
    capabilities: RawCapabilities,
    #[serde(default)]
    generation: RawGeneration,
    #[serde(default)]
    cache: RawCache,
    #[serde(default)]
    protocol_settings: RawProtocolSettings,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawModelDefaults {
    #[serde(default)]
    capabilities: RawCapabilities,
    #[serde(default)]
    generation: RawGeneration,
    #[serde(default)]
    cache: RawCache,
    #[serde(default)]
    protocol_settings: RawProtocolSettings,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawProviderConfig {
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    api_key_env: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    models: IndexMap<String, RawModelConfig>,
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    pub(crate) retry: Option<super::RawRetryConfig>,
    #[serde(default)]
    pub(crate) reviewer: Option<ProviderReviewerBackend>,
    #[serde(default)]
    auth: Option<RawAuth>,
    #[serde(default)]
    endpoints: Option<RawEndpoints>,
    #[serde(default)]
    transport: RuntimeTransportConfig,
    #[serde(default)]
    headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    query: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    capabilities: RawCapabilities,
    #[serde(default)]
    generation: RawGeneration,
    #[serde(default)]
    cache: RawCache,
    #[serde(default)]
    protocol_settings: RawProtocolSettings,
}

pub(crate) struct ResolvedProviderParts {
    pub protocol: Option<String>,
    pub default_model: String,
    pub models: BTreeMap<String, RuntimeModelConfig>,
    pub protocol_settings: ProtocolSettings,
    pub reviewer: Option<ProviderReviewerBackend>,
    pub auth: RuntimeAuthConfig,
    pub endpoints: RuntimeEndpoints,
    pub transport: RuntimeTransportConfig,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
}

pub(crate) fn resolve_provider(
    name: &str,
    raw: RawProviderConfig,
    catalog: &Catalog,
) -> Result<ResolvedProviderParts> {
    let path = format!("providers.{name}");
    let (default_model, models) = select_models(&path, raw.model, raw.models)?;
    let auth = resolve_auth(&path, raw.auth, raw.api_key, raw.api_key_env)?;
    let endpoints = resolve_endpoints(&path, raw.endpoints, raw.base_url)?;
    let defaults = RawModelDefaults {
        capabilities: raw.capabilities,
        generation: raw.generation,
        cache: raw.cache,
        protocol_settings: raw.protocol_settings,
    };
    let models = models
        .into_iter()
        .map(|(model_key, model)| {
            let resolved = resolve_model(
                &path,
                &model_key,
                model,
                raw.protocol.as_deref(),
                &defaults,
                catalog,
            )?;
            Ok((model_key, resolved))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    Ok(ResolvedProviderParts {
        protocol: raw.protocol,
        default_model,
        models,
        protocol_settings: ProtocolSettings::default(),
        reviewer: raw.reviewer,
        auth,
        endpoints,
        transport: raw.transport,
        headers: raw.headers,
        query: raw.query,
    })
}

fn select_models(
    path: &str,
    default_model: Option<String>,
    models: IndexMap<String, RawModelConfig>,
) -> Result<(String, IndexMap<String, RawModelConfig>)> {
    if models.is_empty() {
        let model = default_model.ok_or_else(|| anyhow!("{path}.model is required"))?;
        let mut models = IndexMap::new();
        models.insert(model.clone(), RawModelConfig::default());
        return Ok((model, models));
    }
    if models.len() == 1 {
        let sole = models.keys().next().expect("single model").clone();
        let default = match default_model {
            Some(model) if model == sole => model,
            Some(model) => bail!("{path}.model '{model}' is not defined under {path}.models"),
            None => sole,
        };
        return Ok((default, models));
    }
    let default = default_model.ok_or_else(|| {
        anyhow!("{path}.model is required when several models are defined under {path}.models")
    })?;
    if !models.contains_key(&default) {
        bail!("{path}.model '{default}' is not defined under {path}.models");
    }
    Ok((default, models))
}

fn resolve_auth(
    path: &str,
    auth: Option<RawAuth>,
    api_key: Option<String>,
    api_key_env: Option<String>,
) -> Result<RuntimeAuthConfig> {
    if api_key.is_some() && api_key_env.is_some() {
        bail!("{path}.api_key and {path}.api_key_env cannot both be set");
    }
    let Some(auth) = auth else {
        return Ok(RuntimeAuthConfig {
            scheme: crate::model_runtime::AuthScheme::Bearer,
            name: None,
            credential: api_key,
            credential_env: api_key_env,
        });
    };
    if api_key.is_some() && auth.credential.is_some() {
        bail!("{path}.api_key conflicts with {path}.auth.credential");
    }
    if api_key_env.is_some() && auth.credential_env.is_some() {
        bail!("{path}.api_key_env conflicts with {path}.auth.credential_env");
    }
    Ok(RuntimeAuthConfig {
        scheme: auth
            .scheme
            .unwrap_or(crate::model_runtime::AuthScheme::Bearer),
        name: auth.name,
        credential: auth.credential.or(api_key),
        credential_env: auth.credential_env.or(api_key_env),
    })
}

fn resolve_endpoints(
    path: &str,
    endpoints: Option<RawEndpoints>,
    base_url: Option<String>,
) -> Result<RuntimeEndpoints> {
    let Some(endpoints) = endpoints else {
        let base_url = base_url
            .ok_or_else(|| anyhow!("{path}.base_url or {path}.endpoints.base_url is required"))?;
        return Ok(RuntimeEndpoints {
            base_url,
            responses: RuntimeEndpointOverride::default(),
            completions: RuntimeEndpointOverride::default(),
            anthropic: RuntimeEndpointOverride::default(),
            google: RuntimeEndpointOverride::default(),
            jev: RuntimeEndpointOverride::default(),
        });
    };
    if base_url.is_some() && endpoints.base_url.is_some() {
        bail!("{path}.base_url conflicts with {path}.endpoints.base_url");
    }
    let base_url = endpoints
        .base_url
        .or(base_url)
        .ok_or_else(|| anyhow!("{path}.base_url or {path}.endpoints.base_url is required"))?;
    Ok(RuntimeEndpoints {
        base_url,
        responses: endpoints.responses,
        completions: endpoints.completions,
        anthropic: endpoints.anthropic,
        google: endpoints.google,
        jev: endpoints.jev,
    })
}

fn resolve_model(
    provider_path: &str,
    model_key: &str,
    raw: RawModelConfig,
    provider_protocol: Option<&str>,
    defaults: &RawModelDefaults,
    catalog: &Catalog,
) -> Result<RuntimeModelConfig> {
    let path = format!("{provider_path}.models.{model_key}");
    for (field, value) in [
        ("context_window", raw.context_window),
        ("input_limit", raw.input_limit),
        ("output_limit", raw.output_limit),
        (
            "effective_input_limit_tokens",
            raw.effective_input_limit_tokens,
        ),
    ] {
        if value == Some(0) {
            bail!("{path}.{field} must be greater than zero");
        }
    }
    let routing_name = raw.model_override.as_deref().unwrap_or(model_key);
    let lookup_key = raw.metadata_model.as_deref().unwrap_or(routing_name);
    let metadata = catalog.lookup(lookup_key);
    if raw.metadata_model.is_some() && metadata.is_none() {
        bail!("{path}.metadata_model does not identify an official model: {lookup_key}");
    }
    let protocol = raw
        .protocol
        .as_deref()
        .or(provider_protocol)
        .unwrap_or("completions");
    let source = |model: bool, provider: bool, official: bool| {
        if model {
            "model"
        } else if provider {
            "provider"
        } else if official {
            "models.dev"
        } else {
            "letcode"
        }
        .to_owned()
    };
    let explicit_bool = |value: Option<AutoBool>| matches!(value, Some(AutoBool::Bool(_)));
    let mut metadata_sources = BTreeMap::new();
    for (key, local, inherited, official) in [
        (
            "tools",
            raw.capabilities.tools,
            defaults.capabilities.tools,
            metadata.and_then(|meta| meta.tools),
        ),
        (
            "reasoning",
            raw.capabilities.reasoning,
            defaults.capabilities.reasoning,
            metadata.and_then(|meta| meta.reasoning),
        ),
        (
            "input_images",
            raw.capabilities.input_images,
            defaults.capabilities.input_images,
            metadata.and_then(|meta| meta.input_images),
        ),
        (
            "input_pdf",
            raw.capabilities.input_pdf,
            defaults.capabilities.input_pdf,
            metadata.and_then(|meta| meta.input_pdf),
        ),
        (
            "temperature",
            raw.capabilities.temperature,
            defaults.capabilities.temperature,
            metadata.and_then(|meta| meta.temperature),
        ),
        (
            "top_p",
            raw.capabilities.top_p,
            defaults.capabilities.top_p,
            metadata.and_then(|meta| meta.top_p),
        ),
    ] {
        metadata_sources.insert(
            format!("capabilities.{key}"),
            source(
                explicit_bool(local),
                explicit_bool(inherited),
                official.is_some(),
            ),
        );
    }
    for (key, local, official) in [
        (
            "context_window",
            raw.context_window,
            metadata.and_then(|meta| meta.context),
        ),
        (
            "input_limit",
            raw.input_limit,
            metadata.and_then(|meta| meta.input),
        ),
        (
            "output_limit",
            raw.output_limit,
            metadata.and_then(|meta| meta.output),
        ),
    ] {
        metadata_sources.insert(
            key.to_owned(),
            source(local.is_some(), false, official.is_some()),
        );
    }
    metadata_sources.insert(
        "generation.max_output_tokens".into(),
        source(
            raw.generation
                .max_output_tokens
                .as_ref()
                .is_some_and(|value| !matches!(value, GenerationValue::Auto)),
            defaults
                .generation
                .max_output_tokens
                .as_ref()
                .is_some_and(|value| !matches!(value, GenerationValue::Auto)),
            metadata.and_then(|meta| meta.output).is_some(),
        ),
    );
    let explicit_effort = |generation: &RawGeneration| {
        generation
            .reasoning_effort
            .as_ref()
            .is_some_and(|value| !matches!(value, GenerationValue::Auto))
    };
    let model_effort = explicit_effort(&raw.generation);
    let provider_effort = explicit_effort(&defaults.generation);
    let capabilities = raw
        .capabilities
        .overlay(defaults.capabilities.clone())
        .resolve(metadata);
    let generation = raw.generation.overlay(defaults.generation.clone());
    let cache = raw.cache.overlay(defaults.cache.clone()).resolve();
    let (protocol_settings, async_tools) = raw
        .protocol_settings
        .overlay(defaults.protocol_settings.clone())
        .resolve(&path, protocol, routing_name)?;
    let output_limit = raw
        .output_limit
        .or_else(|| metadata.and_then(|meta| meta.output));
    let (max_output_tokens, output_auto) = match generation.max_output_tokens {
        Some(GenerationValue::Auto) | None if capabilities.generation.max_output_tokens => {
            (Some(output_limit.unwrap_or(DEFAULT_OUTPUT_TOKENS)), true)
        }
        Some(GenerationValue::Auto) | None => (None, false),
        Some(value) => (value.resolve(), false),
    };
    let automatic_effort = capabilities.reasoning
        && protocol_settings.value.get("thinking_budget").is_none()
        && protocol_settings
            .value
            .get("anthropic_thinking")
            .and_then(|thinking| thinking.get("mode"))
            .and_then(toml::Value::as_str)
            .is_none_or(|mode| mode == "adaptive");
    let reasoning_effort = match generation.reasoning_effort {
        Some(GenerationValue::Auto) | None => {
            metadata.filter(|_| automatic_effort).and_then(|meta| {
                meta.reasoning_default
                    .as_ref()
                    .filter(|default| default.kind == "effort")
                    .and_then(|default| default.value.as_str())
                    .filter(|effort| {
                        generation
                            .reasoning_efforts
                            .as_ref()
                            .is_none_or(|allowed| allowed.iter().any(|value| value == effort))
                    })
                    .map(str::to_owned)
            })
        }
        Some(value) => value.resolve(),
    };
    let reasoning_efforts = generation.reasoning_efforts.unwrap_or_else(|| {
        let mut choices = metadata
            .filter(|_| automatic_effort)
            .map(|meta| meta.reasoning_efforts.clone())
            .unwrap_or_default();
        if !choices.is_empty()
            && let Some(effort) = &reasoning_effort
            && !choices.contains(effort)
        {
            choices.push(effort.clone());
        }
        choices
    });
    metadata_sources.insert(
        "generation.reasoning_effort".into(),
        source(model_effort, provider_effort, reasoning_effort.is_some()),
    );
    Ok(RuntimeModelConfig {
        display: raw
            .display
            .or_else(|| metadata.map(|meta| meta.name.clone())),
        context_window: raw
            .context_window
            .or_else(|| metadata.and_then(|meta| meta.context)),
        input_limit: raw
            .input_limit
            .or_else(|| metadata.and_then(|meta| meta.input)),
        output_limit,
        output_auto,
        effective_input_limit_tokens: raw.effective_input_limit_tokens,
        service_tiers: metadata
            .map(|meta| meta.service_tiers.clone())
            .unwrap_or_default(),
        metadata_model: metadata.map(|meta| meta.id.clone()),
        metadata_sources,
        protocol: raw.protocol,
        model_override: raw.model_override,
        transport: raw.transport,
        capabilities: capabilities.clone(),
        generation: RuntimeGenerationDefaults {
            async_tools,
            temperature: generation.temperature,
            top_p: generation.top_p,
            max_output_tokens,
            reasoning_effort,
            reasoning_efforts,
            reasoning_summary: generation.reasoning_summary,
            text_verbosity: generation.text_verbosity,
            parallel_tool_calls: generation.parallel_tool_calls,
            service_tier: generation.service_tier,
        },
        cache,
        protocol_settings,
    })
}

#[cfg(test)]
#[path = "../../tests/internal/config/model/tests.rs"]
mod tests;
