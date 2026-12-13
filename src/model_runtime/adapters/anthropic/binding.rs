use crate::model_runtime::{
    BindingFlavor, BindingIdentity, FailureKind, FailurePhase, GenerationSupport, ModelFailure,
    ModelStreamDecoder, PreparedHttpRequest, PreparedRequestCacheInspection,
    PreparedRequestInspection, ProtocolAdapter, ProtocolBindInput, ProtocolBinding, ProtocolId,
    ReplayScope, ResponseMode, RetryHint, StructuredOutputSupport,
};

use super::super::inspection::{prepared_body, prepared_inspection, stable_request_fingerprint};
use super::super::json::JsonDecoder;
use super::decoder::{AnthropicDecoder, AnthropicHttpErrorEnvelope, anthropic_provider_error};
use super::request::{AnthropicRequest, AnthropicSettings};

use serde_json::Value;
use std::sync::Arc;

pub(super) fn strip_anthropic_cache_markers(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(strip_anthropic_cache_markers),
        Value::Object(fields) => {
            fields.remove("cache_control");
            fields.values_mut().for_each(strip_anthropic_cache_markers);
        }
        _ => {}
    }
}

pub(super) fn contains_anthropic_cache_marker(value: &Value) -> bool {
    match value {
        Value::Array(values) => values.iter().any(contains_anthropic_cache_marker),
        Value::Object(fields) => {
            fields
                .get("cache_control")
                .is_some_and(|cache| cache.get("type").and_then(Value::as_str) == Some("ephemeral"))
                || fields.values().any(contains_anthropic_cache_marker)
        }
        _ => false,
    }
}

const ANTHROPIC_REASONING_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub(super) fn anthropic_legacy_thinking_model(model: &str) -> bool {
    let model = super::super::model_id::normalize(model);
    [
        "claude-opus-4-5",
        "claude-sonnet-4-5",
        "claude-haiku-4-5",
        "claude-opus-4.5",
        "claude-sonnet-4.5",
        "claude-haiku-4.5",
    ]
    .iter()
    .any(|prefix| {
        model == *prefix
            || model
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('-'))
    })
}

pub(crate) struct AnthropicAdapter;

impl AnthropicAdapter {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl ProtocolAdapter for AnthropicAdapter {
    fn protocol_id(&self) -> ProtocolId {
        ProtocolId::new("anthropic").expect("built-in protocol id")
    }

    fn default_endpoint_path(&self) -> &str {
        "/messages"
    }

    fn bind(&self, input: ProtocolBindInput) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
        if input.flavor.as_str() != "standard" {
            return Err(
                ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                    .with_code("unsupported_anthropic_flavor"),
            );
        }
        let settings = AnthropicSettings::parse(&input.protocol_settings).map_err(|detail| {
            ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                .with_code("invalid_anthropic_settings")
                .with_detail(detail)
        })?;
        if let Some(thinking) = &settings.anthropic_thinking
            && thinking
                .mode
                .as_deref()
                .is_some_and(|mode| mode != "disabled")
            && (!input.capabilities.reasoning || !input.generation_support.reasoning)
        {
            return Err(
                ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                    .with_code("invalid_anthropic_thinking"),
            );
        }
        let generation_support = GenerationSupport {
            temperature: input.generation_support.temperature,
            top_p: input.generation_support.top_p,
            max_output_tokens: input.generation_support.max_output_tokens,
            stop_sequences: input.generation_support.stop_sequences,
            reasoning: input.capabilities.reasoning
                && input.generation_support.reasoning
                && settings
                    .anthropic_thinking
                    .as_ref()
                    .is_none_or(|thinking| thinking.mode.as_deref() != Some("disabled")),
            reasoning_summary: false,
            text_verbosity: false,
            parallel_tool_calls: false,
            service_tier: input.capabilities.service_tier && input.generation_support.service_tier,
            structured_output: input
                .generation_support
                .structured_output
                .filter(|support| *support == StructuredOutputSupport::JsonSchema),
        };
        Ok(Arc::new(AnthropicBinding {
            identity: input.binding_identity,
            flavor: input.flavor,
            endpoint: input.endpoint,
            capabilities: input.capabilities,
            generation_support,
            settings,
        }))
    }
}

pub(super) struct AnthropicBinding {
    pub(super) identity: BindingIdentity,
    pub(super) flavor: BindingFlavor,
    pub(super) endpoint: String,
    pub(super) capabilities: crate::model_runtime::RouteCapabilities,
    pub(super) generation_support: GenerationSupport,
    pub(super) settings: AnthropicSettings,
}

impl ProtocolBinding for AnthropicBinding {
    fn binding_identity(&self) -> &BindingIdentity {
        &self.identity
    }

    fn flavor(&self) -> &BindingFlavor {
        &self.flavor
    }

    fn replay_scope(&self) -> ReplayScope {
        ReplayScope::Protocol
    }

    fn generation_support(&self) -> &GenerationSupport {
        &self.generation_support
    }

    fn default_reasoning_efforts(&self, model: &str) -> &'static [&'static str] {
        if self
            .settings
            .anthropic_thinking
            .as_ref()
            .is_some_and(|settings| matches!(settings.mode.as_deref(), Some("disabled" | "budget")))
        {
            return &[];
        }
        if anthropic_legacy_thinking_model(model) {
            return &[];
        }
        let model = super::super::model_id::normalize(model);
        if [
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-opus-4.6",
            "claude-sonnet-4.6",
        ]
        .iter()
        .any(|prefix| {
            model == *prefix
                || model
                    .strip_prefix(prefix)
                    .is_some_and(|suffix| suffix.starts_with('-'))
        }) {
            return &["low", "medium", "high", "max"];
        }
        ANTHROPIC_REASONING_EFFORTS
    }

    fn prepare_request(
        &self,
        input: &crate::model_runtime::ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure> {
        AnthropicRequest::prepare(self, input)
    }

    fn inspect_prepared_request(
        &self,
        request: &PreparedHttpRequest,
        stable_request: Option<&PreparedHttpRequest>,
    ) -> Result<PreparedRequestInspection, ModelFailure> {
        let mut body = prepared_body(request)?;
        let hint_serialized = contains_anthropic_cache_marker(&body);
        let fields = body.as_object_mut().ok_or_else(|| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("prepared_request_shape")
        })?;
        let mut prompt_units = fields
            .remove("system")
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default();
        prompt_units.extend(
            fields
                .remove("messages")
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default(),
        );
        fields.remove("max_tokens");
        prompt_units
            .iter_mut()
            .for_each(strip_anthropic_cache_markers);
        strip_anthropic_cache_markers(&mut body);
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
                routing_key: None,
            },
        )
    }

    fn new_decoder(&self, mode: ResponseMode) -> Box<dyn ModelStreamDecoder> {
        match mode {
            ResponseMode::Json => {
                let progress_updates = self.settings.progress_updates();
                Box::new(JsonDecoder::new(move |value| {
                    super::decoder::decode_anthropic_json(value, progress_updates)
                }))
            }
            ResponseMode::Sse | ResponseMode::WebSocket => {
                Box::new(AnthropicDecoder::new(self.settings.progress_updates()))
            }
        }
    }

    fn decode_http_error(
        &self,
        status: u16,
        body: &[u8],
        retry_hint: RetryHint,
    ) -> Option<ModelFailure> {
        let envelope = serde_json::from_slice::<AnthropicHttpErrorEnvelope>(body).ok()?;
        let error = envelope.error?;
        let mut failure = anthropic_provider_error(Some(error));
        failure.phase = FailurePhase::Transport;
        failure.status = Some(status);
        failure.retry_hint = if status == 429 || status == 529 || status >= 500 {
            retry_hint
        } else {
            RetryHint::Never
        };
        Some(failure)
    }
}

impl AnthropicBinding {
    pub(super) fn accepts_replay(&self, replay: &crate::model_runtime::OpaqueReplayState) -> bool {
        replay.namespace == "anthropic.thinking_blocks"
            && replay.version == 1
            && replay.producer.scope == ReplayScope::Protocol
            && replay.producer.protocol_id.as_str() == "anthropic"
            && replay.producer.profile_identity.is_none()
            && replay.producer.route_identity.is_none()
    }
}
