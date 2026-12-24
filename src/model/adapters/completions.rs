mod binding;
mod decoder;
mod request;
mod variant;

pub(crate) use binding::CompletionsAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model/adapters/completions/completions_tests.rs"]
mod tests;
