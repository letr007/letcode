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
    assert!(crate::agent::delegation::is_system_expert("historian"));
    assert!(
        !crate::agent::delegation::DELEGATION_EXPERTS
            .iter()
            .any(|expert| expert.agent_name == "historian")
    );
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
