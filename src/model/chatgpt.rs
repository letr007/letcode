mod account;
mod login;
mod protocol;
mod routing;

pub(super) use account::request_failure;
pub(crate) use account::{Account, Profile, profiles};
pub(crate) use login::{CallbackInput, Login};
pub(super) use routing::TurnRouting;

pub(crate) const API: &str = "https://api.openai.com/v1";
const ISSUER: &str = "https://auth.openai.com";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";

#[cfg(test)]
#[path = "../../tests/internal/model/chatgpt/chatgpt_tests.rs"]
mod tests;
