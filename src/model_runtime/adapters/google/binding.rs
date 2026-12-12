use crate::model_runtime::{
    BindingFlavor, BindingIdentity, FailureKind, FailurePhase, GenerationSupport, ModelFailure,
    ModelRequestInput, ModelStreamDecoder, PreparedHttpRequest, PreparedRequestCacheInspection,
    PreparedRequestInspection, ProtocolAdapter, ProtocolBindInput, ProtocolBinding, ProtocolId,
    ReplayScope, ResponseMode, RetryHint,
};

use std::sync::Arc;

use super::super::inspection::{prepared_body, prepared_inspection, stable_request_fingerprint};
use super::super::json::JsonDecoder;
use super::decoder::{
    GoogleDecoder, GoogleHttpErrorEnvelope, UnsupportedResponseMode, google_provider_error,
};
use super::request::{GoogleSettings, prepare};

pub(crate) struct GoogleAdapter;

impl GoogleAdapter {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl ProtocolAdapter for GoogleAdapter {
    fn protocol_id(&self) -> ProtocolId {
        ProtocolId::new("google").expect("built-in protocol id")
    }

    fn default_endpoint_path(&self) -> &str {
        "/v1beta/models"
    }

    fn bind(&self, input: ProtocolBindInput) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
        if input.flavor.as_str() != "standard" {
            return Err(
                ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                    .with_code("unsupported_google_flavor"),
            );
        }
        let settings: GoogleSettings =
            input
                .protocol_settings
                .value
                .clone()
                .try_into()
                .map_err(|error| {
                    ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                        .with_code("invalid_google_settings")
                        .with_detail(error.to_string())
                })?;
        if settings.thinking_budget.is_some_and(|budget| budget < -1) {
            return Err(
                ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                    .with_code("invalid_google_settings")
                    .with_detail("thinking_budget must be at least -1"),
            );
        }
        let mut generation_support = input.generation_support;
        generation_support.reasoning &= input.capabilities.reasoning;
        generation_support.reasoning_summary = false;
        generation_support.text_verbosity = false;
        generation_support.parallel_tool_calls = false;
        generation_support.service_tier = false;
        Ok(Arc::new(GoogleBinding {
            identity: input.binding_identity,
            flavor: input.flavor,
            endpoint: input.endpoint,
            capabilities: input.capabilities,
            generation_support,
            settings,
        }))
    }
}

pub(super) struct GoogleBinding {
    pub(super) identity: BindingIdentity,
    pub(super) flavor: BindingFlavor,
    pub(super) endpoint: String,
    pub(super) capabilities: crate::model_runtime::RouteCapabilities,
    pub(super) generation_support: GenerationSupport,
    pub(super) settings: GoogleSettings,
}

impl ProtocolBinding for GoogleBinding {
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
        let model = super::super::model_id::normalize(model);
        if self.settings.thinking_budget.is_some() || model.starts_with("gemini-2.5-") {
            return &[];
        }
        if model.starts_with("gemini-3.1-flash-lite-image") {
            return &["minimal", "high"];
        }
        if model.starts_with("gemini-4-hydrogen") {
            return &["low", "medium", "high", "xhigh"];
        }
        if model.starts_with("gemini-3.5-flash") || model.starts_with("gemini-3.6-flash") {
            return &["minimal", "low", "medium", "high"];
        }
        &["low", "medium", "high"]
    }

    fn prepare_request(
        &self,
        input: &ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure> {
        prepare(
            &self.endpoint,
            &self.capabilities,
            &self.generation_support,
            &self.settings,
            input,
        )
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
        let mut prompt_units = Vec::new();
        if let Some(system) = fields.remove("systemInstruction") {
            prompt_units.push(system);
        }
        prompt_units.extend(
            fields
                .remove("contents")
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default(),
        );
        if let Some(generation_config) = fields
            .get_mut("generationConfig")
            .and_then(serde_json::Value::as_object_mut)
        {
            generation_config.remove("maxOutputTokens");
            if generation_config.is_empty() {
                fields.remove("generationConfig");
            }
        }
        prepared_inspection(
            body,
            prompt_units,
            &request.prompt_unit_origins,
            PreparedRequestCacheInspection {
                hint_serialized: false,
                retention_sent: None,
                local_prefix_fingerprint: stable_request_fingerprint(stable_request, false),
                routing_key: None,
            },
        )
    }

    fn new_decoder(&self, mode: ResponseMode) -> Box<dyn ModelStreamDecoder> {
        match mode {
            ResponseMode::Sse => Box::new(GoogleDecoder::new()),
            ResponseMode::Json => Box::new(JsonDecoder::new(GoogleDecoder::decode_json_response)),
            ResponseMode::WebSocket => Box::new(UnsupportedResponseMode),
        }
    }

    fn decode_http_error(
        &self,
        status: u16,
        body: &[u8],
        retry_hint: RetryHint,
    ) -> Option<ModelFailure> {
        let error = match serde_json::from_slice::<GoogleHttpErrorEnvelope>(body).ok()? {
            GoogleHttpErrorEnvelope::Object { error } => error,
            GoogleHttpErrorEnvelope::Array(items) => items.into_iter().next()?.error,
        };
        let mut failure = google_provider_error(error);
        failure.phase = FailurePhase::Transport;
        failure.status = Some(status);
        failure.retry_hint = if status == 429 || status >= 500 {
            retry_hint
        } else {
            RetryHint::Never
        };
        Some(failure)
    }
}
