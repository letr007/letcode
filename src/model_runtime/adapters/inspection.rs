use crate::model_runtime::{
    FailureKind, FailurePhase, ModelFailure, PreparedHttpRequest, PreparedPromptUnitInspection,
    PreparedRequestCacheInspection, PreparedRequestInspection,
};

use serde_json::Value;

pub(super) fn prepared_body(request: &PreparedHttpRequest) -> Result<Value, ModelFailure> {
    serde_json::from_slice(&request.body).map_err(|error| {
        ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
            .with_code("prepared_request_inspection")
            .with_detail(error.to_string())
    })
}

pub(super) fn prepared_inspection(
    request_shape: Value,
    prompt_units: Vec<Value>,
    prompt_unit_origins: &[Vec<String>],
    cache: PreparedRequestCacheInspection,
) -> Result<PreparedRequestInspection, ModelFailure> {
    let request_shape = serde_json::to_vec(&request_shape).map_err(|error| {
        ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
            .with_code("prepared_request_shape")
            .with_detail(error.to_string())
    })?;
    if prompt_units.len() != prompt_unit_origins.len() {
        return Err(
            ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
                .with_code("prepared_request_origin_mismatch"),
        );
    }
    let prompt_units = prompt_units
        .into_iter()
        .zip(prompt_unit_origins.iter())
        .map(|(unit, origins)| {
            let identity = serde_json::to_vec(&unit).map_err(|error| {
                ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
                    .with_code("prepared_request_unit")
                    .with_detail(error.to_string())
            })?;
            Ok(PreparedPromptUnitInspection {
                identity,
                semantic_segment_ids: origins.clone(),
            })
        })
        .collect::<Result<Vec<_>, ModelFailure>>()?;
    Ok(PreparedRequestInspection {
        request_shape,
        prompt_units,
        cache,
    })
}

pub(super) fn stable_request_fingerprint(
    stable_request: Option<&PreparedHttpRequest>,
    hint_serialized: bool,
) -> Option<String> {
    hint_serialized
        .then(|| stable_request.map(|request| crate::request_builder::sha256_hex(&request.body)))?
}
