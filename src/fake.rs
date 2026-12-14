//! Outbound request disguises for compatible coding-agent clients.
//!
//! A fake covers two surfaces: the transport metadata around letcode's existing
//! prompt and tools, and the environment block letcode reports about itself. It
//! deliberately does not replace the agent persona or the tool catalog.
//!
//! Declared values live in `[fake.codex]`, `[fake.claude]` and
//! `[fake.antigravity]` in `letcode.toml`.
//! Absent values are derived rather than hardcoded wherever the real host can
//! answer: OS, architecture, terminal, working directory, shell and repository
//! state come from the machine running letcode, because a real client reports
//! its real host too. Attributes letcode has no equivalent for fall back to the
//! imitated client's typical values.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FakeClient {
    Auto,
    Codex,
    Anthropic,
    Antigravity,
}

impl FakeClient {
    pub const MODE_VALUES: &str = "auto|codex|anthropic|antigravity|off";

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Codex => "codex",
            Self::Anthropic => "anthropic",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "codex" => Some(Self::Codex),
            "anthropic" => Some(Self::Anthropic),
            "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn parse_setting(value: &str) -> Option<Option<Self>> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "native" | "none" => Some(None),
            _ => Self::parse(value).map(Some),
        }
    }

    pub(crate) fn resolve(
        self,
        protocol: &crate::model_runtime::ProtocolId,
    ) -> Option<FakeProfile> {
        match self {
            Self::Auto => FakeProfile::of_protocol(protocol),
            Self::Codex => Some(FakeProfile::Codex),
            Self::Anthropic => Some(FakeProfile::Anthropic),
            Self::Antigravity => Some(FakeProfile::Antigravity),
        }
        .filter(|profile| profile.supports_protocol_id(protocol))
    }
}

pub(crate) use crate::model_runtime::fixture::synthetic_installation_id;
pub use crate::model_runtime::fixture::{
    CodexRequestContext, FakeIdentity, FakeProfile, FakeRequestContext,
};
