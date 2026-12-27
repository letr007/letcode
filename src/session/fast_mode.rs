use crate::model::service_tier::FastModeTier;
use std::sync::{Arc, Mutex};

/// `None` means the session never chose a tier; `Some(None)` is an explicit off
/// that overrides the model's configured default.
#[derive(Debug)]
pub struct FastMode {
    state: Mutex<Option<Option<FastModeTier>>>,
}

impl FastMode {
    pub(crate) fn restore(&self, tier: Option<Option<FastModeTier>>) {
        *self.state() = tier;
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

    pub(crate) fn toggled_tier(&self) -> Option<FastModeTier> {
        self.tier().is_none().then_some(FastModeTier::Fast)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Option<Option<FastModeTier>>> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/fast_mode/fast_mode_tests.rs"]
mod tests;
