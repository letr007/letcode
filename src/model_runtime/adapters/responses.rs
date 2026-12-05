mod binding;
mod decoder;
mod request;

pub(crate) use binding::ResponsesAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model_runtime/adapters/responses/tests.rs"]
mod tests;
