use super::{
    BindingFlavor, BindingIdentity, FailureKind, FailurePhase, ModelEvent, ModelFailure,
    ModelRequestInput, OpaqueReplayState, PreparedHttpRequest, PreparedRequestInspection,
    ProtocolId, ReplayProducer, ReplayScope, ResponseMode, RetryHint,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// Route-bound profile data passed while creating a binding.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileSettings {
    pub display_name: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProtocolSettings {
    pub value: serde_json::Map<String, Value>,
}

impl ProtocolSettings {
    pub fn new(value: serde_json::Map<String, Value>) -> Self {
        Self { value }
    }

    pub fn deserialize_strict<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_value(Value::Object(self.value.clone()))
    }
}

/// Route capabilities that are known before a request is prepared.
/// All capabilities are default-off until a route explicitly advertises them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RouteCapabilities {
    pub tools: bool,
    pub parallel_tool_calls: bool,
    pub reasoning: bool,
    pub input_images: bool,
    pub input_pdf: bool,
    pub service_tier: bool,
}

/// Generation features supported by a route.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenerationSupport {
    pub temperature: bool,
    pub top_p: bool,
    pub max_output_tokens: bool,
    pub stop_sequences: bool,
    pub reasoning: bool,
    pub reasoning_summary: bool,
    pub text_verbosity: bool,
    pub parallel_tool_calls: bool,
    pub service_tier: bool,
}

/// Input accepted by an adapter. Requests and replay data are intentionally
/// absent; they are supplied only to a route-bound binding at request time.
#[derive(Debug, Clone, PartialEq)]
pub struct ProtocolBindInput {
    pub binding_identity: BindingIdentity,
    pub endpoint: String,
    pub flavor: BindingFlavor,
    pub profile: ProfileSettings,
    pub protocol_settings: ProtocolSettings,
    pub capabilities: RouteCapabilities,
    pub generation_support: GenerationSupport,
}

impl ProtocolBindInput {
    pub fn new(
        binding_identity: BindingIdentity,
        endpoint: impl Into<String>,
        flavor: BindingFlavor,
        profile: ProfileSettings,
        protocol_settings: ProtocolSettings,
        capabilities: RouteCapabilities,
        generation_support: GenerationSupport,
    ) -> Self {
        Self {
            binding_identity,
            endpoint: endpoint.into(),
            flavor,
            profile,
            protocol_settings,
            capabilities,
            generation_support,
        }
    }
}

/// Object-safe protocol adapter; implementations are injected by the caller.
pub trait ProtocolAdapter: Send + Sync {
    fn protocol_id(&self) -> ProtocolId;
    fn default_endpoint_path(&self) -> &str;
    fn default_variant(&self, _model: &str) -> BindingFlavor {
        BindingFlavor::new("standard").expect("valid built-in variant")
    }
    fn bind(&self, input: ProtocolBindInput) -> Result<Arc<dyn ProtocolBinding>, ModelFailure>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistentReasoning {
    Hosted,
    ClientClock,
}

/// Protocol-owned binding. Semantic requests are prepared at call time and are
/// not stored in this route-bound object.
pub trait ProtocolBinding: Send + Sync {
    fn binding_identity(&self) -> &BindingIdentity;
    fn replay_scope(&self) -> ReplayScope;
    fn generation_support(&self) -> &GenerationSupport;
    fn persistent_reasoning(&self) -> Option<PersistentReasoning> {
        None
    }
    fn default_reasoning_efforts(&self, _model: &str) -> &'static [&'static str] {
        &["none", "minimal", "low", "medium", "high", "xhigh", "max"]
    }
    fn prepare_request(
        &self,
        input: &ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure>;
    fn websocket_frame(
        &self,
        _request: &PreparedHttpRequest,
        _previous_response_id: Option<&str>,
        _incremental_prompt_unit_start: Option<usize>,
    ) -> Result<Vec<u8>, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("websocket_unsupported_protocol"),
        )
    }
    fn inspect_prepared_request(
        &self,
        request: &PreparedHttpRequest,
        stable_request: Option<&PreparedHttpRequest>,
    ) -> Result<PreparedRequestInspection, ModelFailure>;
    fn decode_http_error(
        &self,
        _status: u16,
        _body: &[u8],
        _retry_hint: RetryHint,
    ) -> Option<ModelFailure> {
        None
    }
    fn new_decoder(&self, mode: ResponseMode) -> Box<dyn ModelStreamDecoder>;

    fn accepts_replay_state(&self, state: &OpaqueReplayState) -> bool {
        self.replay_scope()
            .is_compatible_with(&state.producer, self.binding_identity())
    }
}

/// Incremental decoder for protocol response bytes.
pub trait ModelStreamDecoder: Send {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure>;
    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure>;
}

impl OpaqueReplayState {
    pub fn from_anthropic_thinking_blocks_json(raw: &str) -> Option<Self> {
        let payload = serde_json::from_str(raw).ok()?;
        Some(Self::new(
            "anthropic.thinking_blocks",
            1,
            ReplayProducer {
                scope: ReplayScope::Protocol,
                protocol_id: ProtocolId::new("anthropic").ok()?,
                profile_identity: None,
                route_identity: None,
            },
            payload,
        ))
    }
}
