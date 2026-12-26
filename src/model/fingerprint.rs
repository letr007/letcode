use super::{
    AuthScheme, BindingFlavor, GenerationSupport, ProtocolId, ProtocolSettings, ResolvedProvider,
    RouteCapabilities, RuntimeCacheConfig, RuntimeGenerationDefaults, RuntimeRetryConfig,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub(crate) fn sha256_hex(input: &[u8]) -> String {
    format!("{:x}", Sha256::digest(input))
}

#[derive(Clone, PartialEq)]
pub struct RuntimeFingerprint {
    pub active_provider: String,
    pub providers: BTreeMap<String, ProviderFingerprint>,
}

impl fmt::Debug for RuntimeFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeFingerprint")
            .field("active_provider", &self.active_provider)
            .field("providers", &self.providers)
            .finish()
    }
}

#[derive(Clone, PartialEq)]
pub struct ProviderFingerprint {
    pub default_model: String,
    pub auth_mode: AuthScheme,
    pub auth_name: Option<String>,
    pub credential_fingerprint: String,
    pub retry: Option<RuntimeRetryConfig>,
    pub endpoint: String,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub connect_timeout_secs: u64,
    pub no_proxy_loopback: bool,
    pub models: BTreeMap<String, ModelFingerprint>,
}

impl fmt::Debug for ProviderFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderFingerprint")
            .field("default_model", &self.default_model)
            .field("auth_mode", &self.auth_mode)
            .field("auth_name", &self.auth_name)
            .field("credential_fingerprint", &self.credential_fingerprint)
            .field("retry", &self.retry)
            .field("endpoint", &self.endpoint)
            .field("headers", &"<hashed>")
            .field("query", &"<hashed>")
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("no_proxy_loopback", &self.no_proxy_loopback)
            .field("models", &self.models)
            .finish()
    }
}

#[derive(Clone, PartialEq)]
pub struct ModelFingerprint {
    pub display: Option<String>,
    pub context_window: Option<u64>,
    pub input_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub output_auto: bool,
    pub service_tiers: Vec<String>,
    pub effective_input_limit_tokens: Option<u64>,
    pub model_override: String,
    pub binding_flavor: BindingFlavor,
    pub protocol_id: ProtocolId,
    pub endpoint: String,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub capabilities: RouteCapabilities,
    pub generation: GenerationSupport,
    pub generation_defaults: RuntimeGenerationDefaults,
    pub async_tools: BTreeSet<String>,
    pub cache: RuntimeCacheConfig,
    pub protocol_settings: ProtocolSettings,
    pub websocket: bool,
}

impl fmt::Debug for ModelFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelFingerprint")
            .field("display", &self.display)
            .field("context_window", &self.context_window)
            .field(
                "effective_input_limit_tokens",
                &self.effective_input_limit_tokens,
            )
            .field("model_override", &self.model_override)
            .field("binding_flavor", &self.binding_flavor)
            .field("protocol_id", &self.protocol_id)
            .field("endpoint", &self.endpoint)
            .field("headers", &"<hashed>")
            .field("query", &"<hashed>")
            .field("capabilities", &self.capabilities)
            .field("generation", &self.generation)
            .field("generation_defaults", &self.generation_defaults)
            .field("async_tools", &self.async_tools)
            .field("cache", &self.cache)
            .field("protocol_settings", &"<redacted>")
            .field("websocket", &self.websocket)
            .finish()
    }
}

impl RuntimeFingerprint {
    pub(super) fn from_resolved(
        active_provider: &str,
        providers: &BTreeMap<String, ResolvedProvider>,
    ) -> Self {
        Self {
            active_provider: active_provider.to_owned(),
            providers: providers
                .iter()
                .map(|(name, provider)| {
                    (
                        name.clone(),
                        ProviderFingerprint {
                            default_model: provider.default_model.clone(),
                            auth_mode: provider.auth.scheme,
                            auth_name: provider
                                .chatgpt
                                .as_ref()
                                .map(|a| a.id.clone())
                                .or_else(|| provider.auth.name.clone()),
                            credential_fingerprint: sha256_hex(
                                provider
                                    .auth
                                    .credential
                                    .as_deref()
                                    .unwrap_or_default()
                                    .as_bytes(),
                            ),
                            retry: provider.retry.clone(),
                            endpoint: provider.endpoint.clone(),
                            headers: provider.headers.clone(),
                            query: provider.query.clone(),
                            connect_timeout_secs: provider.transport.connect_timeout().as_secs(),
                            no_proxy_loopback: provider.transport.no_proxy_loopback(),
                            models: provider
                                .models
                                .iter()
                                .map(|(model, route)| {
                                    (
                                        model.clone(),
                                        ModelFingerprint {
                                            display: route.display.clone(),
                                            context_window: route.context_window,
                                            input_limit: route.input_limit,
                                            output_limit: route.output_limit,
                                            output_auto: route.output_auto,
                                            service_tiers: route.service_tiers.clone(),
                                            effective_input_limit_tokens: route
                                                .effective_input_limit_tokens,
                                            model_override: route.model_override.clone(),
                                            binding_flavor: route.binding_flavor.clone(),
                                            protocol_id: route.protocol_id.clone(),
                                            endpoint: route.endpoint.clone(),
                                            headers: route.headers.clone(),
                                            query: route.query.clone(),
                                            capabilities: route.capabilities.clone(),
                                            generation: route.generation.clone(),
                                            generation_defaults: route.generation_defaults.clone(),
                                            async_tools: route.async_tools.clone(),
                                            cache: route.cache.clone(),
                                            protocol_settings: route.protocol_settings.clone(),
                                            websocket: route.websocket,
                                        },
                                    )
                                })
                                .collect(),
                        },
                    )
                })
                .collect(),
        }
    }
}
