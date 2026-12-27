use serde::{Deserialize, Serialize};

use super::ResolvedModelRoute;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FastModeTier {
    Fast,
    Ultrafast,
}

impl FastModeTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Ultrafast => "ultrafast",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "fast" => Some(Self::Fast),
            "ultrafast" => Some(Self::Ultrafast),
            _ => None,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum ServiceTier {
    #[default]
    Default,
    Auto,
    Priority,
    Flex,
    Fast,
    Ultrafast,
    Standby,
}

impl ServiceTier {
    pub const ALL: [Self; 7] = [
        Self::Default,
        Self::Auto,
        Self::Priority,
        Self::Flex,
        Self::Fast,
        Self::Ultrafast,
        Self::Standby,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Auto => "auto",
            Self::Priority => "priority",
            Self::Flex => "flex",
            Self::Fast => "fast",
            Self::Ultrafast => "ultrafast",
            Self::Standby => "standby",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|tier| tier.as_str() == value)
    }
}

pub fn for_fast_mode(protocol_id: &str, tier: FastModeTier) -> Option<ServiceTier> {
    match (protocol_id, tier) {
        ("responses" | "completions", FastModeTier::Fast) => Some(ServiceTier::Priority),
        ("responses" | "completions", FastModeTier::Ultrafast) => Some(ServiceTier::Ultrafast),
        // Anthropic exposes the fast tier as `speed: "fast"`, not as a service tier.
        ("anthropic", FastModeTier::Fast) => Some(ServiceTier::Fast),
        _ => None,
    }
}

pub fn service_tier_for_fast_mode(
    route: &ResolvedModelRoute,
    tier: FastModeTier,
) -> Option<ServiceTier> {
    supports_fast_mode(route, tier)
        .then(|| for_fast_mode(route.protocol_id.as_str(), tier))
        .flatten()
}

pub fn supports_fast_mode(route: &ResolvedModelRoute, tier: FastModeTier) -> bool {
    if !route.capabilities.service_tier || !route.generation.service_tier {
        return false;
    }
    let Some(service_tier) = for_fast_mode(route.protocol_id.as_str(), tier) else {
        return false;
    };
    route.service_tiers.is_empty()
        || route
            .service_tiers
            .iter()
            .filter_map(|value| official_service_tier(route.protocol_id.as_str(), value))
            .any(|supported| supported == service_tier)
}

fn official_service_tier(protocol_id: &str, value: &str) -> Option<ServiceTier> {
    let tier = ServiceTier::parse(value)?;
    match (protocol_id, tier) {
        // OpenAI exposes its experimental fast mode under the same name as
        // Anthropic's speed tier; on OpenAI protocols it is the priority tier.
        ("responses" | "completions", ServiceTier::Fast) => Some(ServiceTier::Priority),
        _ => Some(tier),
    }
}

pub fn available_fast_modes(route: &ResolvedModelRoute) -> Vec<FastModeTier> {
    [FastModeTier::Fast, FastModeTier::Ultrafast]
        .into_iter()
        .filter(|tier| supports_fast_mode(route, *tier))
        .collect()
}

pub fn off_for_fast_mode(route: &ResolvedModelRoute) -> Option<ServiceTier> {
    (route.generation.service_tier
        && matches!(route.protocol_id.as_str(), "responses" | "completions"))
    .then_some(ServiceTier::Default)
}
