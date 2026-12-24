mod binding;
mod decoder;
mod request;

pub(crate) use binding::ResponsesAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model/adapters/responses/responses_tests.rs"]
mod tests;
