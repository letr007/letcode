use crate::agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory};
use crate::configuration::AppConfig;
use std::sync::Arc;

pub(super) fn routed_agent() -> Agent {
    let dir = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from_str_at_path(
        &dir.path().join("letcode.toml"),
        r#"
config_version = 1
[providers.primary]
auth.type = "none"
protocol = "responses"
base_url = "https://primary.example/v1"
model = "gpt-5.5"
[providers.primary.models."gpt-5.5".capabilities]
service_tier = true
[providers.primary.models."gpt-5.5-mini".capabilities]
service_tier = true
[providers.primary.models.claude-4.capabilities]
service_tier = false
[providers.expert]
auth.type = "none"
base_url = "https://expert.example/v1"
model = "gpt-5.5"
[providers.expert.capabilities]
service_tier = false
"#,
    )
    .unwrap();
    let route = config.active_route();
    let factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
        config.providers,
        config.global.retry,
        config.runtime_catalog,
    ));
    let mut agent = Agent::new(&route.model, 1, 1);
    agent.apply_prepared_route(factory.prepare_route(route).unwrap());
    agent.set_primary_route_factory(factory);
    agent
}
