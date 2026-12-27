use super::catalog::{Catalog, ModelMetadata};
use super::{
    CacheRetention, ProtocolRegistry, ProtocolSettings, ProviderReviewerBackend,
    ResolvedRuntimeCatalog, RuntimeAuthConfig, RuntimeCacheConfig, RuntimeCapabilities,
    RuntimeConfig, RuntimeEndpointOverride, RuntimeEndpoints, RuntimeGenerationConfig,
    RuntimeGenerationDefaults, RuntimeModelConfig, RuntimeModelTransportConfig,
    RuntimeProviderConfig, RuntimeRetryConfig, RuntimeTransportConfig,
};
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, de};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const DEFAULT_OUTPUT_TOKENS: u64 = 32_768;

impl Default for RuntimeRetryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_attempts: 50,
            max_recovery_attempts: 3,
            initial_delay_secs: 1,
            exponential_backoff: true,
            backoff_multiplier: 2.0,
            jitter_secs: 1,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelRetrySettings {
    enabled: Option<bool>,
    max_attempts: Option<usize>,
    max_recovery_attempts: Option<usize>,
    initial_delay_secs: Option<u64>,
    exponential_backoff: Option<bool>,
    backoff_multiplier: Option<f32>,
    jitter_secs: Option<u64>,
}

impl ModelRetrySettings {
    pub(crate) fn global(self) -> Result<RuntimeRetryConfig> {
        let retry = self.overlay(&RuntimeRetryConfig::default());
        retry.validate("global.retry")?;
        Ok(retry)
    }

    fn overlay(self, base: &RuntimeRetryConfig) -> RuntimeRetryConfig {
        RuntimeRetryConfig {
            enabled: self.enabled.unwrap_or(base.enabled),
            max_attempts: self.max_attempts.unwrap_or(base.max_attempts),
            max_recovery_attempts: self
                .max_recovery_attempts
                .unwrap_or(base.max_recovery_attempts),
            initial_delay_secs: self.initial_delay_secs.unwrap_or(base.initial_delay_secs),
            exponential_backoff: self.exponential_backoff.unwrap_or(base.exponential_backoff),
            backoff_multiplier: self.backoff_multiplier.unwrap_or(base.backoff_multiplier),
            jitter_secs: self.jitter_secs.unwrap_or(base.jitter_secs),
        }
    }
}

impl RuntimeRetryConfig {
    pub(super) fn validate(&self, path: &str) -> Result<()> {
        for (key, value, limit) in [
            ("max_attempts", self.max_attempts, 9_000),
            ("max_recovery_attempts", self.max_recovery_attempts, 10),
        ] {
            if value == 0 {
                bail!("{path}.{key} must be greater than 0");
            }
            if value > limit {
                bail!("{path}.{key} must be at most {limit}");
            }
        }
        if self.initial_delay_secs == 0 {
            bail!("{path}.initial_delay_secs must be greater than 0");
        }
        if !(1.0..=10.0).contains(&self.backoff_multiplier) {
            bail!("{path}.backoff_multiplier must be between 1 and 10");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoBool {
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

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum GenerationValue<T> {
    Omit,
    Auto,
    #[serde(untagged)]
    Value(T),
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
struct RawCapabilities {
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
            generation,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGeneration {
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
struct RawCache {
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
struct RawProtocolSettings {
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    completions: Option<Map<String, Value>>,
    #[serde(default)]
    responses: Option<Map<String, Value>>,
    #[serde(default)]
    anthropic: Option<Map<String, Value>>,
    #[serde(default)]
    google: Option<Map<String, Value>>,
    #[serde(default)]
    qwen: Option<Map<String, Value>>,
    #[serde(default)]
    glm: Option<Map<String, Value>>,
}

fn merge_table(
    target: Option<Map<String, Value>>,
    source: Option<Map<String, Value>>,
) -> Option<Map<String, Value>> {
    match (target, source) {
        (None, source) => source,
        (target, None) => target,
        (Some(target), Some(mut source)) => {
            source.extend(target);
            Some(source)
        }
    }
}

// serde_json represents non-finite TOML numbers as null, which optional fields would accept as absent.
fn contains_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.iter().any(contains_null),
        Value::Object(fields) => fields.values().any(contains_null),
        _ => false,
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

    fn take_group(&mut self, name: &str) -> Option<Map<String, Value>> {
        match name {
            "completions" => self.completions.take(),
            "responses" => self.responses.take(),
            "anthropic" => self.anthropic.take(),
            "google" => self.google.take(),
            "qwen" => self.qwen.take(),
            "glm" => self.glm.take(),
            _ => None,
        }
    }

    fn resolve(
        mut self,
        path: &str,
        protocol: &str,
        model: &str,
        registry: &ProtocolRegistry,
    ) -> Result<(ProtocolSettings, Vec<String>)> {
        let async_tools = self
            .responses
            .as_mut()
            .filter(|_| protocol == "responses")
            .and_then(|table| table.remove("async_tools"))
            .map(|value| {
                serde_json::from_value::<Vec<String>>(value)
                    .map_err(|error| anyhow!("{path}.responses.async_tools: {error}"))
            })
            .transpose()?
            .unwrap_or_default();
        let adapter = registry
            .lookup_str(protocol)
            .map_err(|error| anyhow!("{error}"))?;
        let variant = self
            .variant
            .take()
            .unwrap_or_else(|| adapter.default_variant(model).as_str().to_owned());
        let mut table = self.take_group(protocol).unwrap_or_default();
        if protocol == "completions"
            && let Some(specialized) = self.take_group(&variant)
        {
            table.extend(specialized);
        }
        if let Some((key, _)) = table.iter().find(|(_, value)| contains_null(value)) {
            bail!("{path}.protocol_settings.{protocol}.{key} contains a non-finite number");
        }
        table.insert("variant".to_owned(), Value::String(variant));
        Ok((ProtocolSettings::new(table), async_tools))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAuth {
    account: Option<String>,
    #[serde(rename = "type", default)]
    scheme: Option<crate::model::AuthScheme>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default)]
    credential_env: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEndpoints {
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
struct RawModelConfig {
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
struct RawModelDefaults {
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
pub(crate) struct ModelProviderSettings {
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
    retry: Option<ModelRetrySettings>,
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

pub(crate) fn resolve_model_catalog(
    dir: &std::path::Path,
    active_provider: String,
    settings: IndexMap<String, ModelProviderSettings>,
    retry: &RuntimeRetryConfig,
    catalog: &Catalog,
) -> Result<ResolvedRuntimeCatalog> {
    let registry = ProtocolRegistry::builtins();
    let providers = settings
        .into_iter()
        .map(|(name, settings)| {
            let provider = resolve_provider(dir, &name, settings, retry, catalog, &registry)?;
            Ok((name, provider))
        })
        .collect::<Result<_>>()?;
    Ok(RuntimeConfig {
        active_provider,
        providers,
    }
    .validate()?
    .resolve(&registry)?)
}

fn resolve_provider(
    dir: &std::path::Path,
    name: &str,
    raw: ModelProviderSettings,
    retry: &RuntimeRetryConfig,
    catalog: &Catalog,
    registry: &ProtocolRegistry,
) -> Result<RuntimeProviderConfig> {
    let path = format!("providers.{name}");
    let (default_model, models) = select_models(&path, raw.model, raw.models)?;
    let account = raw
        .auth
        .as_ref()
        .and_then(|auth| auth.account.as_deref())
        .map(|id| super::chatgpt::Account::new(dir, id));
    let auth = resolve_auth(&path, raw.auth, raw.api_key, raw.api_key_env)?;
    let endpoints = resolve_endpoints(&path, raw.endpoints, raw.base_url)?;
    if auth.scheme == super::AuthScheme::OpenaiOauth {
        if account.as_ref().is_none_or(|a| a.id.trim().is_empty()) {
            bail!("{path}.auth.account is required for ChatGPT")
        }
        if auth.name.is_some() || auth.credential.is_some() || auth.credential_env.is_some() {
            bail!("{path}.auth cannot combine ChatGPT with an API key or custom authentication")
        }
        if endpoints.base_url.trim_end_matches('/') != super::chatgpt::API
            || endpoints.responses != RuntimeEndpointOverride::default()
            || !raw.query.is_empty()
            || !raw.headers.is_empty()
        {
            bail!(
                "{path} must use https://api.openai.com/v1 without custom endpoints, headers or query parameters for ChatGPT"
            )
        }
    } else if account.is_some() {
        bail!("{path}.auth.account requires openai-oauth")
    }

    let defaults = RawModelDefaults {
        capabilities: raw.capabilities,
        generation: raw.generation,
        cache: raw.cache,
        protocol_settings: raw.protocol_settings,
    };
    let models = models
        .into_iter()
        .map(|(model_key, model)| {
            let mut resolved = resolve_model(
                &path,
                &model_key,
                model,
                raw.protocol.as_deref(),
                &defaults,
                catalog,
                registry,
            )?;
            if account.is_some() {
                if resolved.protocol.as_deref().or(raw.protocol.as_deref()) != Some("responses")
                    || resolved.transport.websocket
                {
                    bail!("{path}.models.{model_key} requires Responses over HTTP for ChatGPT")
                }
                if resolved.protocol_settings.value.get("store") == Some(&Value::Bool(true))
                    || resolved.cache.retention.is_some()
                {
                    bail!(
                        "{path}.models.{model_key} cannot use store or cache retention with ChatGPT"
                    )
                }
                if resolved.output_auto {
                    resolved.generation.max_output_tokens = None;
                    resolved.output_auto = false;
                }
            }
            Ok((model_key, resolved))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    Ok(RuntimeProviderConfig {
        chatgpt: account,
        protocol: raw.protocol,
        retry: Some(raw.retry.unwrap_or_default().overlay(retry)),
        default_model: Some(default_model),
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
            scheme: crate::model::AuthScheme::Bearer,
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
        scheme: auth.scheme.unwrap_or(crate::model::AuthScheme::Bearer),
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
    registry: &ProtocolRegistry,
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
    let declared = raw.capabilities.overlay(defaults.capabilities.clone());
    let infer_reasoning =
        !explicit_bool(declared.reasoning) && metadata.and_then(|m| m.reasoning).is_none();
    let mut capabilities = declared.resolve(metadata);
    let astra =
        protocol == "responses" && matches!(lookup_key, "gpt-6.3-astra" | "openai/gpt-6.3-astra");
    if astra && infer_reasoning {
        capabilities.reasoning = true;
    }
    let generation = raw.generation.overlay(defaults.generation.clone());
    let cache = raw.cache.overlay(defaults.cache.clone()).resolve();
    let (protocol_settings, async_tools) = raw
        .protocol_settings
        .overlay(defaults.protocol_settings.clone())
        .resolve(&path, protocol, routing_name, registry)?;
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
            .and_then(Value::as_str)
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
        if astra && automatic_effort {
            if choices.is_empty() {
                choices.extend(["low", "medium", "high", "xhigh", "max"].map(String::from));
            }
            if !choices.iter().any(|value| value == "persistent") {
                choices.push("persistent".into());
            }
        }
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
