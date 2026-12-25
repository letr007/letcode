use super::*;
#[test]
fn historian_uses_the_existing_optional_expert_route_shape() {
    let raw: RawAgentsConfig = toml::from_str(
        "[historian]\nprovider=\"p\"\nmodel=\"small\"\nallowed_models=[\"p/small\"]",
    )
    .unwrap();
    let historian = raw.historian.unwrap();
    assert_eq!(historian.provider.as_deref(), Some("p"));
    assert_eq!(historian.model.as_deref(), Some("small"));
    assert!(AgentsConfig::default().config_for("historian").is_some());
    assert!(AgentsConfig::default().route_for("historian").is_none());
}

#[test]
fn historian_fallback_is_opt_in_and_exclusive_to_historian() {
    let parse = |s: &str, name: &str| {
        build_agent_config(Some(toml::from_str(s).unwrap()), name, &IndexMap::new())
    };
    assert!(!parse("", "historian").unwrap().fallback_to_main);
    assert!(
        parse("fallback_to_main = true", "historian")
            .unwrap()
            .fallback_to_main
    );
    assert!(parse("fallback_to_main = false", "reviewer").is_err());
    assert!(toml::from_str::<RawAgentConfig>("fallback_to_main = 'yes'").is_err());
}

#[test]
fn supported_agent_names_follow_the_expert_picker_order() {
    let names = supported_agent_names().collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "explorer",
            "fixer",
            "oracle",
            "designer",
            "librarian",
            "general",
            "reviewer",
            "historian"
        ]
    );
    let config = AgentsConfig::default();
    assert!(names.iter().all(|name| config.config_for(name).is_some()));
}
