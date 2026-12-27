use super::Account;
use crate::model::TransportResponse;
use std::sync::OnceLock;

const TURN_STATE: &str = "x-codex-turn-state";

pub(in crate::model) struct TurnRouting {
    session: String,
    state: OnceLock<String>,
}

impl TurnRouting {
    pub(in crate::model) fn new(account: &Account, session: &str) -> Self {
        Self {
            session: account.session_id(session),
            state: OnceLock::new(),
        }
    }

    pub(in crate::model) fn apply(
        &self,
        request: reqwest::RequestBuilder,
    ) -> reqwest::RequestBuilder {
        let request = request.header("session-id", &self.session);
        match self.state.get() {
            Some(state) => request.header(TURN_STATE, state),
            None => request,
        }
    }

    pub(in crate::model) fn capture(&self, response: &mut TransportResponse) {
        if let Some(state) = response
            .headers
            .remove(TURN_STATE)
            .filter(|s| !s.is_empty())
        {
            let _ = self.state.set(state);
        }
    }
}
