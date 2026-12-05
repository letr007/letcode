use crate::model_runtime::{
    FailureKind, FailurePhase, ModelEvent, ModelFailure, ModelStreamDecoder,
};
use serde_json::Value;

pub(super) struct JsonDecoder<F> {
    buffer: Vec<u8>,
    decode: Option<F>,
}

impl<F> JsonDecoder<F> {
    pub(super) fn new(decode: F) -> Self {
        Self {
            buffer: Vec::new(),
            decode: Some(decode),
        }
    }
}

impl<F> ModelStreamDecoder for JsonDecoder<F>
where
    F: FnOnce(Value) -> Result<Vec<ModelEvent>, ModelFailure> + Send,
{
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        if self.decode.is_some() {
            self.buffer.extend_from_slice(chunk);
        }
        Ok(Vec::new())
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        let Some(decode) = self.decode.take() else {
            return Ok(Vec::new());
        };
        let value = serde_json::from_slice(&std::mem::take(&mut self.buffer)).map_err(|error| {
            ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                .with_code("invalid_json_response")
                .with_detail(error.to_string())
        })?;
        decode(value)
    }
}
