mod binding;
mod decoder;
mod request;

pub(crate) use binding::AnthropicAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model/adapters/anthropic/anthropic_tests.rs"]
mod tests;
