use crate::model_runtime::{
    BindingFlavor, BindingIdentity, FailureKind, FailurePhase, GenerationSupport, ModelFailure,
    ModelRequestInput, ModelStreamDecoder, PreparedHttpRequest, PreparedRequestCacheInspection,
    PreparedRequestInspection, ProtocolAdapter, ProtocolBindInput, ProtocolBinding, ProtocolId,
    ReplayScope, ResponseMode, RetryHint, RouteCapabilities, StructuredOutputSupport,
};

use super::super::errors::decode_openai_http_error;
use super::super::inspection::{prepared_body, prepared_inspection, stable_request_fingerprint};
use super::super::json::JsonDecoder;
use super::decoder::{CompletionsDecoder, CompletionsUnsupportedDecoder, decode_json_response};
use super::request::{CompletionsRequest, CompletionsTool};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) use super::variant::CompletionsFlavor;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompletionsSettings {
    #[serde(default = "default_include_usage")]
    pub(super) include_usage: bool,
    #[serde(default)]
    pub(super) max_tokens_field: Option<MaxTokensField>,
    #[serde(default)]
    pub(super) developer_role: Option<DeveloperRole>,
    #[serde(default)]
    pub(super) thinking_budget: Option<u32>,
    #[serde(default)]
    pub(super) preserve_thinking: Option<bool>,
    #[serde(default)]
    pub(super) clear_thinking: Option<bool>,
}

impl Default for CompletionsSettings {
    fn default() -> Self {
        Self {
            include_usage: true,
            max_tokens_field: None,
            developer_role: None,
            thinking_budget: None,
            preserve_thinking: None,
            clear_thinking: None,
        }
    }
}

fn default_include_usage() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MaxTokensField {
    MaxTokens,
    MaxCompletionTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DeveloperRole {
    Developer,
    System,
}

impl DeveloperRole {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Developer => "developer",
            Self::System => "system",
        }
    }
}

impl CompletionsSettings {
    pub(super) fn max_tokens_field(&self, flavor: CompletionsFlavor) -> MaxTokensField {
        self.max_tokens_field.unwrap_or(match flavor {
            CompletionsFlavor::Standard
            | CompletionsFlavor::Qwen
            | CompletionsFlavor::Kimi
            | CompletionsFlavor::Minimax => MaxTokensField::MaxCompletionTokens,
            CompletionsFlavor::DeepSeek | CompletionsFlavor::Glm | CompletionsFlavor::Doubao => {
                MaxTokensField::MaxTokens
            }
        })
    }

    pub(super) fn developer_role(&self, flavor: CompletionsFlavor) -> DeveloperRole {
        self.developer_role.unwrap_or(match flavor {
            CompletionsFlavor::Standard => DeveloperRole::Developer,
            CompletionsFlavor::DeepSeek
            | CompletionsFlavor::Qwen
            | CompletionsFlavor::Kimi
            | CompletionsFlavor::Glm
            | CompletionsFlavor::Doubao
            | CompletionsFlavor::Minimax => DeveloperRole::System,
        })
    }
}

fn completions_generation_support(
    declared: &GenerationSupport,
    capabilities: &RouteCapabilities,
    flavor: CompletionsFlavor,
) -> GenerationSupport {
    GenerationSupport {
        temperature: declared.temperature,
        top_p: declared.top_p,
        max_output_tokens: declared.max_output_tokens,
        stop_sequences: declared.stop_sequences,
        reasoning: declared.reasoning && capabilities.reasoning,
        reasoning_summary: false,
        text_verbosity: flavor == CompletionsFlavor::Standard && declared.text_verbosity,
        parallel_tool_calls: declared.parallel_tool_calls && capabilities.parallel_tool_calls,
        service_tier: flavor == CompletionsFlavor::Standard
            && declared.service_tier
            && capabilities.service_tier,
        structured_output: match flavor {
            CompletionsFlavor::DeepSeek => declared
                .structured_output
                .map(|_| StructuredOutputSupport::JsonObject),
            _ => declared.structured_output,
        },
    }
}

impl ProtocolAdapter for CompletionsAdapter {
    fn protocol_id(&self) -> ProtocolId {
        ProtocolId::new("completions").expect("built-in protocol id is valid")
    }

    fn default_endpoint_path(&self) -> &str {
        "/chat/completions"
    }

    fn default_variant(&self, endpoint: &str) -> BindingFlavor {
        BindingFlavor::new(CompletionsFlavor::for_endpoint(endpoint).as_str())
            .expect("built-in completions flavor id is valid")
    }

    fn bind(&self, input: ProtocolBindInput) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
        let flavor = CompletionsFlavor::parse(&input.flavor).ok_or_else(|| {
            ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                .with_code("unsupported_completions_flavor")
        })?;
        let settings: CompletionsSettings =
            input
                .protocol_settings
                .deserialize_strict()
                .map_err(|error| {
                    ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                        .with_code("invalid_completions_settings")
                        .with_detail(error.to_string())
                })?;
        if (flavor != CompletionsFlavor::Qwen
            && (settings.thinking_budget.is_some() || settings.preserve_thinking.is_some()))
            || (flavor != CompletionsFlavor::Glm && settings.clear_thinking.is_some())
        {
            return Err(ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                .with_code("invalid_completions_settings")
                .with_detail("thinking_budget/preserve_thinking require qwen; clear_thinking requires glm"));
        }
        let generation_support =
            completions_generation_support(&input.generation_support, &input.capabilities, flavor);
        Ok(Arc::new(CompletionsBinding {
            identity: input.binding_identity,
            flavor,
            flavor_id: input.flavor,
            endpoint: input.endpoint,
            capabilities: input.capabilities,
            generation_support,
            settings,
        }))
    }
}

pub(crate) struct CompletionsAdapter;

impl CompletionsAdapter {
    pub(crate) fn new() -> Self {
        Self
    }
}

pub(super) struct CompletionsBinding {
    pub(super) identity: BindingIdentity,
    pub(super) flavor: CompletionsFlavor,
    pub(super) flavor_id: BindingFlavor,
    pub(super) endpoint: String,
    pub(super) capabilities: RouteCapabilities,
    pub(super) generation_support: GenerationSupport,
    pub(super) settings: CompletionsSettings,
}

impl ProtocolBinding for CompletionsBinding {
    fn binding_identity(&self) -> &BindingIdentity {
        &self.identity
    }
    fn flavor(&self) -> &BindingFlavor {
        &self.flavor_id
    }
    fn replay_scope(&self) -> ReplayScope {
        if self.flavor.replay_namespace().is_some() {
            ReplayScope::Profile
        } else {
            ReplayScope::None
        }
    }
    fn generation_support(&self) -> &GenerationSupport {
        &self.generation_support
    }
    fn default_reasoning_efforts(&self, model: &str) -> &'static [&'static str] {
        self.flavor.reasoning_efforts(model, &self.settings)
    }
    fn accepts_replay_state(&self, state: &crate::model_runtime::OpaqueReplayState) -> bool {
        self.flavor.replay_namespace() == Some(state.namespace.as_str())
            && state.version == 1
            && self
                .replay_scope()
                .is_compatible_with(&state.producer, &self.identity)
    }

    fn prepare_request(
        &self,
        input: &ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure> {
        let (mut request, message_origins) = CompletionsRequest::from_input(self, input)?;
        if self.flavor == CompletionsFlavor::Standard && input.cache.enabled {
            request.prompt_cache_key = Some(cache_key_for_completions(self, input, &request)?);
        }
        let body = serde_json::to_vec(&request).map_err(|error| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
                .with_code("request_serialization")
                .with_detail(error.to_string())
        })?;
        let response_mode = if input.control.stream {
            ResponseMode::Sse
        } else {
            ResponseMode::Json
        };
        let mut protocol_headers = BTreeMap::new();
        protocol_headers.insert(
            "accept".into(),
            match response_mode {
                ResponseMode::Sse => "text/event-stream",
                ResponseMode::Json => "application/json",
                ResponseMode::WebSocket => "application/json",
            }
            .into(),
        );
        protocol_headers.insert("content-type".into(), "application/json".into());
        Ok(PreparedHttpRequest {
            method: crate::model_runtime::HttpMethod::Post,
            url: self.endpoint.clone(),
            protocol_headers,
            body,
            prompt_unit_origins: input
                .segment_origins
                .iter()
                .map(|origin| vec![origin.clone()])
                .chain(message_origins)
                .collect(),
            response_mode,
        })
    }

    fn inspect_prepared_request(
        &self,
        request: &PreparedHttpRequest,
        stable_request: Option<&PreparedHttpRequest>,
    ) -> Result<PreparedRequestInspection, ModelFailure> {
        let mut body = prepared_body(request)?;
        let fields = body.as_object_mut().ok_or_else(|| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("prepared_request_shape")
        })?;
        let prompt_units = fields
            .remove("messages")
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default();
        let routing_key = fields
            .remove("prompt_cache_key")
            .and_then(|value| value.as_str().map(str::to_owned))
            .filter(|value| !value.is_empty());
        let hint_serialized = routing_key.is_some();
        prepared_inspection(
            body,
            prompt_units,
            &request.prompt_unit_origins,
            PreparedRequestCacheInspection {
                hint_serialized,
                retention_sent: None,
                local_prefix_fingerprint: stable_request_fingerprint(
                    stable_request,
                    hint_serialized,
                ),
                routing_key,
            },
        )
    }

    fn new_decoder(&self, mode: ResponseMode) -> Box<dyn ModelStreamDecoder> {
        match mode {
            ResponseMode::Sse => {
                Box::new(CompletionsDecoder::new(self.flavor, self.identity.clone()))
            }
            ResponseMode::Json => {
                let flavor = self.flavor;
                let identity = self.identity.clone();
                Box::new(JsonDecoder::new(move |value| {
                    decode_json_response(value, flavor, identity)
                }))
            }
            ResponseMode::WebSocket => Box::new(CompletionsUnsupportedDecoder),
        }
    }

    fn decode_http_error(
        &self,
        status: u16,
        body: &[u8],
        retry_hint: RetryHint,
    ) -> Option<ModelFailure> {
        if self.flavor == CompletionsFlavor::Minimax
            && let Some(mut failure) = super::decoder::minimax_http_error(body)
        {
            failure.status = Some(status);
            failure.kind = match status {
                401 | 403 => FailureKind::Authentication,
                429 => FailureKind::RateLimited,
                _ => FailureKind::Http,
            };
            if status == 429 || status >= 500 {
                failure.retry_hint = retry_hint;
            }
            return Some(failure);
        }
        let mut failure = decode_openai_http_error(status, body, retry_hint)?;
        if self
            .flavor
            .quota_unavailable(failure.code.as_deref().unwrap_or_default())
        {
            failure.retry_hint = RetryHint::Never;
        }
        Some(failure)
    }
}

pub(super) fn cache_key_for_completions(
    binding: &CompletionsBinding,
    input: &ModelRequestInput,
    request: &CompletionsRequest,
) -> Result<String, ModelFailure> {
    #[derive(Serialize)]
    struct StableCacheShape<'a> {
        model: &'a str,
        tools: &'a [CompletionsTool],
        temperature: Option<f32>,
        top_p: Option<f32>,
        max_tokens: Option<u32>,
        max_completion_tokens: Option<u32>,
        stop: &'a [String],
        reasoning_effort: &'a Option<String>,
        verbosity: Option<&'static str>,
        parallel_tool_calls: Option<bool>,
        service_tier: Option<&'static str>,
    }

    let namespace = input.cache.namespace.as_deref().unwrap_or("completions");
    let shape = StableCacheShape {
        model: &request.model,
        tools: &request.tools,
        temperature: request.temperature,
        top_p: request.top_p,
        max_tokens: request.max_tokens,
        max_completion_tokens: request.max_completion_tokens,
        stop: &request.stop,
        reasoning_effort: &request.options.reasoning_effort,
        verbosity: request.verbosity,
        parallel_tool_calls: request.parallel_tool_calls,
        service_tier: request.service_tier,
    };
    let wire = serde_json::to_vec(&shape).map_err(|error| {
        ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
            .with_code("cache_identity_serialization")
            .with_detail(error.to_string())
    })?;
    let digest = crate::request_builder::sha256_hex(&wire);
    let prefix = format!(
        "{namespace}:{}:{}",
        binding.identity.profile_identity.as_str(),
        binding.identity.route_identity.as_str()
    );
    if prefix.len() + 1 + 16 <= 64 {
        let hash_len = (64 - prefix.len() - 1).min(digest.len());
        Ok(format!("{prefix}:{}", &digest[..hash_len]))
    } else {
        let full = format!("{prefix}:{digest}");
        Ok(crate::request_builder::sha256_hex(full.as_bytes()))
    }
}
