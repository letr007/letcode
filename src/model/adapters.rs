mod anthropic;
mod completions;
mod encoding;
mod errors;
mod google;
mod inspection;
mod json;
mod model_id;
mod responses;
mod sse;
#[cfg(test)]
mod validation;
mod wire;

use super::ProtocolAdapter;
use std::sync::Arc;

pub(crate) use anthropic::AnthropicAdapter;
pub(crate) use completions::CompletionsAdapter;
pub(crate) use google::GoogleAdapter;
pub(crate) use responses::ResponsesAdapter;
pub(crate) use sse::IncrementalSseFramer;
#[cfg(test)]
pub(crate) use validation::PlaceholderAdapter;

pub(crate) fn default_endpoint_path(protocol: &str) -> Option<&'static str> {
    match protocol {
        "responses" => Some("/responses"),
        "completions" => Some("/chat/completions"),
        "anthropic" => Some("/messages"),
        "google" => Some("/v1beta/models"),
        "jev" => Some("/v1/systemone"),
        _ => None,
    }
}

pub(crate) fn builtins() -> impl IntoIterator<Item = Arc<dyn ProtocolAdapter>> {
    [
        Arc::new(ResponsesAdapter::new()) as Arc<dyn ProtocolAdapter>,
        Arc::new(CompletionsAdapter::new()) as Arc<dyn ProtocolAdapter>,
        Arc::new(AnthropicAdapter::new()) as Arc<dyn ProtocolAdapter>,
        Arc::new(GoogleAdapter::new()) as Arc<dyn ProtocolAdapter>,
    ]
}

#[cfg(test)]
#[path = "../../tests/internal/model/adapters/adapters_tests.rs"]
mod tests;
