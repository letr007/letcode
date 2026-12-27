use super::route_config::{effective_protocol_settings, protocol_variant, resolved_model_protocol};
use super::{
    BindingFlavor, BindingIdentity, GenerationSupport, ProfileIdentity, ProfileSettings,
    ProtocolBindInput, ProtocolBinding, ProtocolId, ProtocolRegistry, ProtocolSettings,
    ProviderReviewerBackend, ProviderTransport, RouteCapabilities, RouteIdentity,
    RuntimeAuthConfig, RuntimeCacheConfig, RuntimeConfig, RuntimeConfigError, RuntimeFingerprint,
    RuntimeGenerationDefaults, RuntimeProviderConfig, RuntimeRetryConfig, adapters,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

impl RuntimeConfig {
    pub fn resolve(
        &self,
        registry: &ProtocolRegistry,
    ) -> Result<ResolvedRuntimeCatalog, RuntimeConfigError> {
        let mut providers = BTreeMap::new();
        for (provider_name, provider) in &self.providers {
            providers.insert(
                provider_name.clone(),
                ResolvedProvider::new(provider_name, provider, registry)?,
            );
        }
        ResolvedRuntimeCatalog::new(self.active_provider.clone(), providers)
    }
}

fn without_variant(settings: &ProtocolSettings) -> ProtocolSettings {
    let mut value = settings.value.clone();
    value.remove("variant");
    ProtocolSettings::new(value)
}

fn merge_query(
    provider_query: &BTreeMap<String, String>,
    endpoint_query: &BTreeMap<String, String>,
    provider: &str,
    model: &str,
) -> Result<BTreeMap<String, String>, RuntimeConfigError> {
    let mut merged = provider_query.clone();
    for (key, value) in endpoint_query {
        if let Some(existing) = merged.get(key) {
            return Err(RuntimeConfigError::InvalidValue {
                field: format!("providers.{provider}.models.{model}.query.{key}"),
                reason: format!("conflicts with provider query value '{existing}'"),
            });
        }
        merged.insert(key.clone(), value.clone());
    }
    Ok(merged)
}

#[derive(Clone)]
pub struct ResolvedProvider {
    pub name: String,
    pub reviewer: Option<ProviderReviewerBackend>,
    pub default_model: String,
    pub retry: Option<RuntimeRetryConfig>,
    pub(crate) chatgpt: Option<super::chatgpt::Account>,
    pub auth: RuntimeAuthConfig,
    pub endpoint: String,
    pub jev_endpoint: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub transport: Arc<ProviderTransport>,
    pub models: BTreeMap<String, ResolvedModelRoute>,
}

impl ResolvedProvider {
    fn new(
        name: &str,
        config: &RuntimeProviderConfig,
        registry: &ProtocolRegistry,
    ) -> Result<Self, RuntimeConfigError> {
        let transport = Arc::new(
            ProviderTransport::new_for_endpoint(
                &config.transport,
                Some(&config.endpoints.base_url),
            )
            .map_err(|error| RuntimeConfigError::InvalidValue {
                field: format!("providers.{name}.transport"),
                reason: error.to_string(),
            })?,
        );
        let mut models = BTreeMap::new();
        let auth = config.auth.snapshot(name)?;
        for (model_name, model) in &config.models {
            let model_override = model
                .model_override
                .clone()
                .unwrap_or_else(|| model_name.clone());
            let protocol_name = resolved_model_protocol(config, model);
            let settings = effective_protocol_settings(config, model);
            let protocol_settings = without_variant(&settings);
            let protocol = ProtocolId::new(protocol_name)
                .map_err(|_| RuntimeConfigError::UnknownProtocol(protocol_name.to_owned()))?;
            if registry.lookup(&protocol).is_none() {
                return Err(RuntimeConfigError::UnknownProtocol(protocol.to_string()));
            }
            let adapter = registry
                .lookup(&protocol)
                .ok_or_else(|| RuntimeConfigError::UnknownProtocol(protocol.to_string()))?;
            let (endpoint, endpoint_query) = config
                .endpoints
                .endpoint_for(&protocol, adapter.default_endpoint_path())?;
            let binding_flavor = if config.chatgpt.is_some() {
                BindingFlavor::new("chatgpt").expect("built-in flavor")
            } else {
                protocol_variant(&settings)
                    .map_err(|reason| RuntimeConfigError::InvalidValue {
                        field: format!(
                            "providers.{name}.models.{model_name}.protocol_settings.variant"
                        ),
                        reason,
                    })?
                    .unwrap_or_else(|| adapter.default_variant(&model_override))
            };
            let capabilities: RouteCapabilities = model.capabilities.clone().into();
            let declared_generation = model.capabilities.declared_generation();
            let binding = adapter
                .bind(ProtocolBindInput::new(
                    BindingIdentity::new(
                        protocol.clone(),
                        ProfileIdentity::new(name).map_err(|error| {
                            RuntimeConfigError::InvalidValue {
                                field: format!("providers.{name}"),
                                reason: error.to_string(),
                            }
                        })?,
                        RouteIdentity::new(format!("{name}/{model_name}")).map_err(|error| {
                            RuntimeConfigError::InvalidValue {
                                field: format!("providers.{name}.models.{model_name}"),
                                reason: error.to_string(),
                            }
                        })?,
                    ),
                    endpoint.clone(),
                    binding_flavor.clone(),
                    ProfileSettings {
                        display_name: None,
                        model: Some(model_override.clone()),
                    },
                    protocol_settings.clone(),
                    capabilities.clone(),
                    declared_generation,
                ))
                .map_err(|error| RuntimeConfigError::InvalidBinding {
                    field: format!("providers.{name}.models.{model_name}.binding"),
                    code: error.code.clone(),
                    detail: (!error.detail().is_empty()).then(|| error.detail().to_owned()),
                    reason: error.to_string(),
                })?;
            let generation = binding.generation_support().clone();
            let persistent = model.generation.reasoning_effort.as_deref() == Some("persistent")
                || model
                    .generation
                    .reasoning_efforts
                    .iter()
                    .any(|value| value == "persistent");
            if persistent && binding.persistent_reasoning().is_none() {
                return Err(RuntimeConfigError::InvalidValue {
                    field: format!("providers.{name}.models.{model_name}.generation"),
                    reason: "persistent reasoning is not supported by this protocol binding".into(),
                });
            }
            for (field, requested, supported) in [
                (
                    "temperature",
                    model.generation.temperature.is_some(),
                    generation.temperature,
                ),
                ("top_p", model.generation.top_p.is_some(), generation.top_p),
                (
                    "max_output_tokens",
                    model.generation.max_output_tokens.is_some(),
                    generation.max_output_tokens,
                ),
                (
                    "reasoning_effort",
                    model.generation.reasoning_effort.is_some()
                        || !model.generation.reasoning_efforts.is_empty(),
                    generation.reasoning,
                ),
                (
                    "reasoning_summary",
                    model.generation.reasoning_summary.is_some(),
                    generation.reasoning_summary,
                ),
                (
                    "text_verbosity",
                    model.generation.text_verbosity.is_some(),
                    generation.text_verbosity,
                ),
                (
                    "service_tier",
                    model.generation.service_tier.is_some(),
                    generation.service_tier,
                ),
            ] {
                if requested && !supported {
                    return Err(RuntimeConfigError::InvalidValue {
                        field: format!("providers.{name}.models.{model_name}.generation.{field}"),
                        reason: "is not supported by this protocol binding".into(),
                    });
                }
            }
            models.insert(
                model_name.clone(),
                ResolvedModelRoute {
                    provider: name.to_owned(),
                    model: model_name.clone(),
                    display: model.display.clone(),
                    context_window: model.context_window,
                    input_limit: model.input_limit,
                    output_limit: model.output_limit,
                    output_auto: model.output_auto,
                    service_tiers: model.service_tiers.clone(),
                    metadata_model: model.metadata_model.clone(),
                    metadata_sources: model.metadata_sources.clone(),
                    effective_input_limit_tokens: model.effective_input_limit_tokens,
                    model_override: model_override.clone(),
                    binding_flavor,
                    protocol_id: protocol.clone(),
                    endpoint: endpoint.clone(),
                    chatgpt: config.chatgpt.clone(),
                    auth: auth.clone(),
                    headers: config.headers.clone(),
                    query: merge_query(&config.query, &endpoint_query, name, model_name)?,
                    capabilities,
                    generation,
                    generation_defaults: model.generation.clone(),
                    async_tools: model.generation.async_tools.iter().cloned().collect(),
                    cache: model.cache.clone(),
                    protocol_settings,
                    retry: config.retry.clone(),
                    websocket: model.transport.websocket,
                    transport: transport.clone(),
                    binding,
                },
            );
        }
        let jev_endpoint = if config.reviewer == Some(ProviderReviewerBackend::Jev)
            || config.endpoints.jev.path.is_some()
        {
            let protocol_id = ProtocolId::new("jev").expect("valid protocol identifier");
            let adapter_path = adapters::default_endpoint_path(protocol_id.as_str())
                .ok_or_else(|| RuntimeConfigError::UnknownProtocol(protocol_id.to_string()))?;
            let (url, endpoint_query) =
                config.endpoints.endpoint_for(&protocol_id, adapter_path)?;
            if endpoint_query.is_empty() {
                Some(url)
            } else {
                let mut parsed_url = reqwest::Url::parse(&url).map_err(|error| {
                    RuntimeConfigError::InvalidValue {
                        field: format!("providers.{name}.endpoints.jev"),
                        reason: error.to_string(),
                    }
                })?;
                for (k, v) in &endpoint_query {
                    parsed_url.query_pairs_mut().append_pair(k, v);
                }
                Some(parsed_url.to_string())
            }
        } else {
            None
        };

        Ok(Self {
            name: name.to_owned(),
            reviewer: config.reviewer,
            default_model: config.default_model.clone().unwrap_or_default(),
            retry: config.retry.clone(),
            chatgpt: config.chatgpt.clone(),
            auth: auth.clone(),
            endpoint: config.endpoints.base_url.clone(),
            jev_endpoint,
            headers: config.headers.clone(),
            query: config.query.clone(),
            transport,
            models,
        })
    }
}

#[derive(Clone)]
pub struct ResolvedModelRoute {
    pub provider: String,
    pub model: String,
    pub display: Option<String>,
    pub context_window: Option<u64>,
    pub input_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub output_auto: bool,
    pub service_tiers: Vec<String>,
    pub metadata_model: Option<String>,
    pub metadata_sources: BTreeMap<String, String>,
    pub effective_input_limit_tokens: Option<u64>,
    pub model_override: String,
    pub binding_flavor: BindingFlavor,
    pub protocol_id: ProtocolId,
    pub endpoint: String,
    pub(crate) chatgpt: Option<super::chatgpt::Account>,
    pub auth: RuntimeAuthConfig,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub capabilities: RouteCapabilities,
    pub generation: GenerationSupport,
    pub generation_defaults: RuntimeGenerationDefaults,
    pub async_tools: BTreeSet<String>,
    pub cache: RuntimeCacheConfig,
    pub protocol_settings: ProtocolSettings,
    pub retry: Option<RuntimeRetryConfig>,
    pub websocket: bool,
    pub transport: Arc<ProviderTransport>,
    pub binding: Arc<dyn ProtocolBinding>,
}

impl ResolvedModelRoute {
    #[cfg(test)]
    pub fn binding(&self) -> &Arc<dyn ProtocolBinding> {
        &self.binding
    }

    #[cfg(test)]
    pub fn bind_input(&self) -> Result<ProtocolBindInput, RuntimeConfigError> {
        Ok(ProtocolBindInput::new(
            BindingIdentity::new(
                self.protocol_id.clone(),
                ProfileIdentity::new(self.provider.clone()).map_err(|error| {
                    RuntimeConfigError::InvalidValue {
                        field: "provider".into(),
                        reason: error.to_string(),
                    }
                })?,
                RouteIdentity::new(format!("{}/{}", self.provider, self.model)).map_err(
                    |error| RuntimeConfigError::InvalidValue {
                        field: "route".into(),
                        reason: error.to_string(),
                    },
                )?,
            ),
            self.endpoint.clone(),
            self.binding_flavor.clone(),
            ProfileSettings {
                display_name: None,
                model: Some(self.model_override.clone()),
            },
            self.protocol_settings.clone(),
            self.capabilities.clone(),
            self.generation.clone(),
        ))
    }
}

#[derive(Clone)]
pub struct ResolvedRuntimeCatalog {
    pub active_provider: String,
    pub providers: BTreeMap<String, ResolvedProvider>,
    pub fingerprint: RuntimeFingerprint,
}

impl fmt::Debug for ResolvedRuntimeCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedRuntimeCatalog")
            .field("active_provider", &self.active_provider)
            .field("providers", &self.providers.keys().collect::<Vec<_>>())
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

impl ResolvedRuntimeCatalog {
    fn new(
        active_provider: String,
        providers: BTreeMap<String, ResolvedProvider>,
    ) -> Result<Self, RuntimeConfigError> {
        if providers.is_empty() {
            return Err(RuntimeConfigError::Missing("providers".into()));
        }
        if !providers.contains_key(&active_provider) {
            return Err(RuntimeConfigError::InvalidValue {
                field: "active_provider".into(),
                reason: "provider is not resolved".into(),
            });
        }
        let fingerprint = RuntimeFingerprint::from_resolved(&active_provider, &providers);
        Ok(Self {
            active_provider,
            providers,
            fingerprint,
        })
    }

    pub fn route(&self, provider: &str, model: &str) -> Option<&ResolvedModelRoute> {
        self.providers.get(provider)?.models.get(model)
    }

    pub fn fingerprint(&self) -> &RuntimeFingerprint {
        &self.fingerprint
    }
}
