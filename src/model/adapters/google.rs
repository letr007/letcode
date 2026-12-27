mod binding;
mod decoder;
mod request;

pub(crate) use binding::GoogleAdapter;

#[cfg(test)]
#[path = "../../../tests/internal/model/adapters/google/google_tests.rs"]
mod tests;
