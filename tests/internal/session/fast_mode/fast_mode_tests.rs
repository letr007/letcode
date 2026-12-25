use super::*;

#[test]
fn toggle_switches_between_fast_and_explicit_off() {
    let mode = FastMode::load("letcode.toml", false);
    assert_eq!(mode.tier_override(), None);
    assert_eq!(mode.toggle(), FastModeToggle::Enabled);
    assert_eq!(mode.tier_override(), Some(Some(FastModeTier::Fast)));
    assert_eq!(mode.toggle(), FastModeToggle::Disabled);
    assert_eq!(mode.tier_override(), Some(None));
    assert_eq!(mode.toggle(), FastModeToggle::Enabled);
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

#[test]
fn prepared_disable_commits_an_explicit_off() {
    let mode = FastMode::load("letcode.toml", true);
    let prepared = mode
        .prepare_disable()
        .expect("active tier prepares a disable");
    assert_eq!(mode.tier(), Some(FastModeTier::Fast));
    prepared.commit();
    assert_eq!(mode.tier_override(), Some(None));
    assert!(mode.prepare_disable().is_none());
}

#[test]
fn startup_restores_only_the_exact_supported_tier() {
    let dir = tempfile::tempdir().unwrap();
    let config = crate::configuration::AppConfig::load_from_str_at_path(
        &dir.path().join("letcode.toml"),
        r#"config_version = 1
[providers.test]
base_url = "https://example.invalid/v1"
auth.type = "none"
model = "gpt-5.5"
"#,
    )
    .unwrap();
    let route = config.runtime_catalog.route("test", "gpt-5.5");
    assert_eq!(
        FastMode::restore(None, true, route).tier(),
        Some(FastModeTier::Fast)
    );
    assert_eq!(
        FastMode::restore(Some("fast"), true, route).tier(),
        Some(FastModeTier::Fast)
    );
    assert_eq!(
        FastMode::restore(Some("ultrafast"), true, route).tier_override(),
        None
    );
    assert_eq!(FastMode::restore(None, true, None).tier_override(), None);
}
