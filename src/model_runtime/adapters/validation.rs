use crate::model_runtime::{
    BindingFlavor, BindingIdentity, FailureKind, FailurePhase, ModelEvent, ModelFailure,
    ModelRequestInput, ModelStreamDecoder, PreparedHttpRequest, PreparedRequestInspection,
    ProtocolAdapter, ProtocolBindInput, ProtocolBinding, ProtocolId, ReplayScope,
};

use super::default_endpoint_path;

use std::sync::Arc;

pub(crate) struct PlaceholderAdapter {
    pub(super) protocol_id: ProtocolId,
}

impl PlaceholderAdapter {
    pub(crate) fn new(protocol_id: ProtocolId) -> Self {
        Self { protocol_id }
    }
}

impl ProtocolAdapter for PlaceholderAdapter {
    fn protocol_id(&self) -> ProtocolId {
        self.protocol_id.clone()
    }

    fn default_endpoint_path(&self) -> &str {
        default_endpoint_path(self.protocol_id.as_str()).unwrap_or("/")
    }

    fn bind(&self, input: ProtocolBindInput) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
        Ok(Arc::new(ValidationOnlyBinding {
            identity: input.binding_identity,
            flavor: input.flavor,
            generation_support: input.generation_support,
        }))
    }
}

pub(super) struct ValidationOnlyBinding {
    pub(super) identity: BindingIdentity,
    pub(super) flavor: BindingFlavor,
    generation_support: crate::model_runtime::GenerationSupport,
}

impl ProtocolBinding for ValidationOnlyBinding {
    fn binding_identity(&self) -> &BindingIdentity {
        &self.identity
    }

    fn flavor(&self) -> &BindingFlavor {
        &self.flavor
    }

    fn replay_scope(&self) -> ReplayScope {
        ReplayScope::Route
    }

    fn prepare_request(
        &self,
        _input: &ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Prepare, FailureKind::UnsupportedProtocol)
                .with_code("validation_only_adapter"),
        )
    }

    fn inspect_prepared_request(
        &self,
        _request: &PreparedHttpRequest,
        _stable_request: Option<&PreparedHttpRequest>,
    ) -> Result<PreparedRequestInspection, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Prepare, FailureKind::UnsupportedProtocol)
                .with_code("validation_only_adapter"),
        )
    }

    fn generation_support(&self) -> &crate::model_runtime::GenerationSupport {
        &self.generation_support
    }

    fn new_decoder(
        &self,
        _mode: crate::model_runtime::ResponseMode,
    ) -> Box<dyn ModelStreamDecoder> {
        Box::new(ValidationOnlyDecoder)
    }
}

pub(super) struct ValidationOnlyDecoder;

impl ModelStreamDecoder for ValidationOnlyDecoder {
    fn push(&mut self, _chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Decode, FailureKind::UnsupportedProtocol)
                .with_code("validation_only_adapter"),
        )
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Finish, FailureKind::UnsupportedProtocol)
                .with_code("validation_only_adapter"),
        )
    }
}
