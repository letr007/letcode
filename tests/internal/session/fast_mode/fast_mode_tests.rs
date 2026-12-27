use super::*;

#[test]
fn toggle_switches_between_fast_and_explicit_off() {
    let mode = FastMode::load("letcode.toml", false);
    assert_eq!(mode.tier_override(), None);
    mode.set(mode.toggled_tier());
    assert_eq!(mode.tier_override(), Some(Some(FastModeTier::Fast)));
    mode.set(mode.toggled_tier());
    assert_eq!(mode.tier_override(), Some(None));
    mode.set(mode.toggled_tier());
    assert_eq!(mode.tier_override(), Some(Some(FastModeTier::Fast)));
}

#[test]
fn set_stores_requested_tier_verbatim() {
    let mode = FastMode::load("letcode.toml", false);
    assert!(mode.set(Some(FastModeTier::Ultrafast)));
    assert_eq!(mode.tier(), Some(FastModeTier::Ultrafast));
    assert!(mode.set(None));
    assert_eq!(mode.tier_override(), Some(None));
}
