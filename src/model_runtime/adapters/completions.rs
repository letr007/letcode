mod binding;
mod decoder;
mod request;
mod variant;

pub(crate) use binding::CompletionsAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model_runtime/adapters/completions/tests.rs"]
mod tests;
