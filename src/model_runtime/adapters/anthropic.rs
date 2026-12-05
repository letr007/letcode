mod binding;
mod decoder;
mod request;

pub(crate) use binding::AnthropicAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model_runtime/adapters/anthropic/tests.rs"]
mod tests;
