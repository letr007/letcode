use crate::model::{
    BindingFlavor, BindingIdentity, FailureKind, FailurePhase, GenerationSupport, ModelFailure,
    ModelRequestInput, ModelStreamDecoder, OpaqueReplayState, PreparedHttpRequest,
    PreparedRequestCacheInspection, PreparedRequestInspection, ProtocolAdapter, ProtocolBindInput,
    ProtocolBinding, ProtocolId, ReplayScope, ResponseMode, RetryHint,
};

use super::super::errors::decode_openai_http_error;
use super::super::inspection::{prepared_body, prepared_inspection, stable_request_fingerprint};
use super::super::json::JsonDecoder;
use super::decoder::{ResponsesDecoder, ResponsesWebSocketDecoder};
use super::request::{ResponsesRequest, responses_prompt_unit_origins};

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResponsesFlavor {
    Standard,
    ChatGpt,
    DeepSeek,
}

impl ResponsesFlavor {
    pub(super) fn parse(flavor: &BindingFlavor) -> Option<Self> {
        match flavor.as_str() {
            "standard" => Some(Self::Standard),
            "chatgpt" => Some(Self::ChatGpt),
            "deepseek" => Some(Self::DeepSeek),
            _ => None,
        }
    }

    pub(super) fn namespace(self) -> &'static str {
        match self {
            Self::Standard => "responses.reasoning",
            Self::ChatGpt => "responses.reasoning.chatgpt",
            Self::DeepSeek => "responses.reasoning.deepseek",
        }
    }
}

pub(crate) struct ResponsesAdapter;

impl ResponsesAdapter {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl ProtocolAdapter for ResponsesAdapter {
    fn protocol_id(&self) -> ProtocolId {
        ProtocolId::new("responses").expect("built-in protocol id is valid")
    }

    fn default_endpoint_path(&self) -> &str {
        "/responses"
    }

    fn default_variant(&self, model: &str) -> BindingFlavor {
        let model = super::super::model_id::normalize(model);
        BindingFlavor::new(if model == "deepseek" || model.starts_with("deepseek-") {
            "deepseek"
        } else {
            "standard"
        })
        .expect("valid built-in variant")
    }

    fn bind(&self, input: ProtocolBindInput) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
        let flavor = ResponsesFlavor::parse(&input.flavor).ok_or_else(|| {
            ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                .with_code("unsupported_responses_flavor")
                .with_detail(format!(
                    "unsupported Responses flavor: {}",
                    input.flavor.as_str()
                ))
        })?;
        let settings: ResponsesSettings =
            input
                .protocol_settings
                .deserialize_strict()
                .map_err(|error| {
                    ModelFailure::new(FailurePhase::Bind, FailureKind::InvalidRequest)
                        .with_code("invalid_responses_settings")
                        .with_detail(error.to_string())
                })?;
        let mut generation_support = input.generation_support;
        generation_support.reasoning_summary = generation_support.reasoning;
        generation_support.text_verbosity = true;
        generation_support.stop_sequences = false;
        if flavor == ResponsesFlavor::ChatGpt {
            generation_support.temperature = false;
            generation_support.top_p = false;
            generation_support.max_output_tokens = false;
        }
        Ok(Arc::new(ResponsesBinding {
            identity: input.binding_identity,
            profile: flavor,
            endpoint: input.endpoint,
            capabilities: input.capabilities,
            generation_support,
            settings,
        }))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResponsesSettings {
    #[serde(default)]
    pub(super) store: Option<bool>,
    #[serde(default)]
    pub(super) include: Vec<String>,
}

pub(super) struct ResponsesBinding {
    pub(super) identity: BindingIdentity,
    pub(super) profile: ResponsesFlavor,
    pub(super) endpoint: String,
    pub(super) capabilities: crate::model::RouteCapabilities,
    pub(super) generation_support: GenerationSupport,
    pub(super) settings: ResponsesSettings,
}

impl ResponsesBinding {
    pub(super) fn accepts_replay(&self, replay: &OpaqueReplayState) -> bool {
        replay.version == 1
            && replay.namespace == self.profile.namespace()
            && replay.producer.scope == self.replay_scope()
            && replay.producer.protocol_id == self.identity.protocol_id
            && replay.producer.profile_identity.as_ref() == Some(&self.identity.profile_identity)
            && replay.producer.route_identity.is_none()
            && self.capabilities.reasoning
    }
}

impl ProtocolBinding for ResponsesBinding {
    fn binding_identity(&self) -> &BindingIdentity {
        &self.identity
    }

    fn replay_scope(&self) -> ReplayScope {
        // Reasoning items are provider/profile-owned and can be replayed on
        // another route in the same configured profile, but not cross-profile.
        ReplayScope::Profile
    }

    fn persistent_reasoning(&self) -> Option<crate::model::PersistentReasoning> {
        use crate::model::PersistentReasoning;
        match self.profile {
            ResponsesFlavor::Standard => Some(PersistentReasoning::Hosted),
            ResponsesFlavor::ChatGpt => Some(PersistentReasoning::ClientClock),
            ResponsesFlavor::DeepSeek => None,
        }
    }

    fn generation_support(&self) -> &GenerationSupport {
        &self.generation_support
    }

    fn decode_http_error(
        &self,
        status: u16,
        body: &[u8],
        retry_hint: RetryHint,
    ) -> Option<ModelFailure> {
        decode_openai_http_error(status, body, retry_hint)
    }

    fn prepare_request(
        &self,
        input: &ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure> {
        let request = ResponsesRequest::from_input(self, input)?;
        let body = serde_json::to_vec(&request).map_err(|error| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
                .with_code("request_serialization")
                .with_detail(error.to_string())
        })?;
        let (accept, response_mode) = if request.stream {
            ("text/event-stream", ResponseMode::Sse)
        } else {
            ("application/json", ResponseMode::Json)
        };
        let mut protocol_headers = BTreeMap::new();
        protocol_headers.insert("accept".into(), accept.into());
        protocol_headers.insert("content-type".into(), "application/json".into());
        Ok(PreparedHttpRequest {
            url: self.endpoint.clone(),
            protocol_headers,
            body,
            prompt_unit_origins: responses_prompt_unit_origins(self, input),
            response_mode,
        })
    }

    fn websocket_frame(
        &self,
        request: &PreparedHttpRequest,
        previous_response_id: Option<&str>,
        incremental_prompt_unit_start: Option<usize>,
    ) -> Result<Vec<u8>, ModelFailure> {
        let mut body: Value = serde_json::from_slice(&request.body).map_err(|error| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("websocket_frame_request")
                .with_detail(error.to_string())
        })?;
        let fields = body.as_object_mut().ok_or_else(|| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("websocket_frame_shape")
        })?;
        if let Some(prompt_unit_start) = incremental_prompt_unit_start {
            let instructions_present = fields
                .get("instructions")
                .is_some_and(|instructions| !instructions.is_null());
            let input_start = prompt_unit_start
                .checked_sub(usize::from(instructions_present))
                .ok_or_else(|| {
                    ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                        .with_code("websocket_frame_input_boundary")
                })?;
            let input = fields
                .get_mut("input")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| {
                    ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                        .with_code("websocket_frame_input")
                })?;
            if input_start > input.len() {
                return Err(
                    ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                        .with_code("websocket_frame_input_boundary"),
                );
            }
            *input = input[input_start..].to_vec();
        }
        fields.remove("stream");
        fields.remove("background");
        fields.insert("type".into(), Value::String("response.create".into()));
        if let Some(previous_response_id) = previous_response_id {
            fields.insert(
                "previous_response_id".into(),
                Value::String(previous_response_id.to_owned()),
            );
        }
        serde_json::to_vec(&body).map_err(|error| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
                .with_code("websocket_frame_serialization")
                .with_detail(error.to_string())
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
        let mut prompt_units = Vec::new();
        if let Some(instructions) = fields.remove("instructions")
            && !instructions.is_null()
        {
            prompt_units.push(serde_json::json!({
                "type": "instructions",
                "content": instructions,
            }));
        }
        prompt_units.extend(
            fields
                .remove("input")
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default(),
        );
        let routing_key = fields
            .remove("prompt_cache_key")
            .and_then(|value| value.as_str().map(str::to_owned))
            .filter(|value| !value.is_empty());
        fields.remove("max_output_tokens");
        let hint_serialized = routing_key.is_some();
        let retention_sent = fields
            .get("prompt_cache_retention")
            .and_then(Value::as_str)
            .and_then(|value| match value {
                "in_memory" => Some(crate::model::CacheRetention::InMemory),
                "24h" => Some(crate::model::CacheRetention::TwentyFourHours),
                _ => None,
            });
        prepared_inspection(
            body,
            prompt_units,
            &request.prompt_unit_origins,
            PreparedRequestCacheInspection {
                hint_serialized,
                retention_sent,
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
            ResponseMode::Sse => Box::new(ResponsesDecoder::new(
                self.identity.clone(),
                self.profile,
                self.replay_scope(),
            )),
            ResponseMode::WebSocket => Box::new(ResponsesWebSocketDecoder {
                inner: ResponsesDecoder::new(
                    self.identity.clone(),
                    self.profile,
                    self.replay_scope(),
                )
                .with_enforced_response_id(),
            }),
            ResponseMode::Json => {
                let identity = self.identity.clone();
                let flavor = self.profile;
                let replay_scope = self.replay_scope();
                Box::new(JsonDecoder::new(move |value: Value| {
                    ResponsesDecoder::new(identity, flavor, replay_scope)
                        .consume_json_response(value)
                }))
            }
        }
    }
}
