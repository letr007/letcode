mod binding;
mod decoder;
mod request;

pub(crate) use binding::GoogleAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model_runtime/adapters/google/tests.rs"]
mod tests;
