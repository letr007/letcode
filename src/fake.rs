//! Outbound request disguises for compatible coding-agent clients.
//!
//! A fake covers two surfaces: the transport metadata around letcode's existing
//! prompt and tools, and the environment block letcode reports about itself. It
//! deliberately does not replace the agent persona or the tool catalog.
//!
//! Declared values live in `[fake.codex]` and `[fake.claude]` in `letcode.toml`.
//! Absent values are derived rather than hardcoded wherever the real host can
//! answer: OS, architecture, terminal, working directory, shell and repository
//! state come from the machine running letcode, because a real client reports
//! its real host too. Attributes letcode has no equivalent for fall back to the
//! imitated client's typical values.

use serde::{Deserialize, Serialize};

/// Disguise mode selected by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FakeClient {
    /// Select the profile that matches the active provider protocol.
    Auto,
    /// Apply the Codex Responses wire profile.
    Codex,
    /// Apply the Claude Code Messages wire profile.
    Anthropic,
}

impl FakeClient {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Codex => "codex",
            Self::Anthropic => "anthropic",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "codex" => Some(Self::Codex),
            "anthropic" => Some(Self::Anthropic),
            _ => None,
        }
    }

    /// Wire profile a request on `protocol` is shaped as. `Auto` follows the
    /// route protocol; an explicit selection applies only to its own protocol.
    /// `None` leaves the route undisguised.
    pub(crate) fn resolve(
        self,
        protocol: &crate::model_runtime::ProtocolId,
    ) -> Option<FakeProfile> {
        match self {
            Self::Auto => FakeProfile::of_protocol(protocol),
            Self::Codex => Some(FakeProfile::Codex),
            Self::Anthropic => Some(FakeProfile::Anthropic),
        }
        .filter(|profile| profile.supports_protocol_id(protocol))
    }
}

pub(crate) use crate::model_runtime::fixture::synthetic_installation_id;
pub use crate::model_runtime::fixture::{
    CodexRequestContext, FakeIdentity, FakeProfile, FakeRequestContext,
};
