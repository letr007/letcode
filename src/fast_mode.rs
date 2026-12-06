use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// `None` means the session never chose a tier; `Some(None)` is an explicit off
/// that overrides the model's configured default.
#[derive(Debug)]
pub struct FastMode {
    state: Mutex<Option<Option<FastModeTier>>>,
}

pub(crate) struct PreparedFastModeDisable {
    mode: Arc<FastMode>,
}

impl FastMode {
    pub fn restore(
        saved: Option<&str>,
        enabled: bool,
        route: Option<&crate::model_runtime::ResolvedModelRoute>,
    ) -> Arc<Self> {
        let requested = match saved {
            Some(name) => FastModeTier::parse(name),
            None => enabled.then_some(FastModeTier::Fast),
        };
        let tier = requested.filter(|&tier| {
            route.is_some_and(|route| {
                crate::model_runtime::service_tier::supports_fast_mode(route, tier)
            })
        });
        Self::new(tier)
    }

    pub fn new(tier: Option<FastModeTier>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(tier.map(Some)),
        })
    }

    #[cfg(test)]
    pub fn load(_config_path: impl Into<std::path::PathBuf>, enabled: bool) -> Arc<Self> {
        Self::new(enabled.then_some(FastModeTier::Fast))
    }

    pub(crate) fn fork(&self) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(*self.state()),
        })
    }

    #[cfg(test)]
    pub fn enabled(&self) -> bool {
        self.tier().is_some()
    }

    pub fn tier(&self) -> Option<FastModeTier> {
        self.tier_override().flatten()
    }

    pub fn tier_override(&self) -> Option<Option<FastModeTier>> {
        *self.state()
    }

    pub fn set(&self, tier: Option<FastModeTier>) -> bool {
        *self.state() = Some(tier);
        true
    }

    pub fn toggle(&self) -> FastModeToggle {
        let mut state = self.state();
        if state.flatten().is_some() {
            *state = Some(None);
            FastModeToggle::Disabled
        } else {
            *state = Some(Some(FastModeTier::Fast));
            FastModeToggle::Enabled
        }
    }

    pub(crate) fn prepare_disable(self: &Arc<Self>) -> Option<PreparedFastModeDisable> {
        self.tier().map(|_| PreparedFastModeDisable {
            mode: Arc::clone(self),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Option<Option<FastModeTier>>> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl PreparedFastModeDisable {
    pub(crate) fn commit(self) {
        let mut state = self.mode.state();
        *state = Some(None);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastModeToggle {
    Enabled,
    Disabled,
    Unavailable,
}

#[cfg(test)]
#[path = "../tests/internal/fast_mode/tests.rs"]
mod tests;
