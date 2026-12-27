use crate::agent::model_request::model_request_from_prompt_plan;
use crate::agent::request_builder::{
    HistoryItem, PromptMessage, TestRequestBuilderInput, build_test_request,
};
use crate::configuration::{AppConfig, ModelRoute};
use crate::projection::user_content::UserMessageContent;
use std::path::Path;

fn load(extra: &str) -> AppConfig {
    AppConfig::load_from_str_at_path(
        Path::new("letcode.toml"),
        &format!(
            r#"
config_version = 1
[providers.gateway]
base_url = "https://example.com/v1"
api_key = "test-key"
model = "kimi-k3"
{extra}
"#
        ),
    )
    .unwrap()
}

#[test]
fn official_defaults_and_explicit_controls_reach_the_wire() {
    let auto = load(
        "[providers.gateway.generation]\nmax_output_tokens = \"auto\"\nreasoning_effort = \"auto\"",
    );
    let route = auto.runtime_catalog.route("gateway", "kimi-k3").unwrap();
    assert_eq!(route.context_window, Some(1_048_576));
    assert_eq!(route.generation_defaults.max_output_tokens, Some(1_048_576));
    assert_eq!(
        route.generation_defaults.reasoning_effort.as_deref(),
        Some("max")
    );
    let model = crate::agent::request_builder::ModelRequestMetadata::from(
        &auto.providers["gateway"].models["kimi-k3"],
    );
    let history = [HistoryItem::UserMessage {
        content: UserMessageContent::new("Hello", vec![]),
    }];
    let build = build_test_request(TestRequestBuilderInput {
        model_id: "kimi-k3",
        model: model.clone(),
        prelude: &[PromptMessage::system("Help")],
        history: &history,
        tools: &[],
        protected_start_index: 0,
    })
    .unwrap();
    let request = model_request_from_prompt_plan(route, &model, &build.prompt_plan, &[]).unwrap();
    let body: serde_json::Value =
        serde_json::from_slice(&route.binding.prepare_request(&request).unwrap().body).unwrap();
    assert!(body["max_completion_tokens"].as_u64().unwrap() > 700_000);
    assert_eq!(body["reasoning_effort"], "max");
    assert!(body.get("temperature").is_none());

    let omit = load(
        "[providers.gateway.generation]\nmax_output_tokens = \"omit\"\nreasoning_effort = \"omit\"",
    );
    let route = omit.runtime_catalog.route("gateway", "kimi-k3").unwrap();
    let model = crate::agent::request_builder::ModelRequestMetadata::from(
        &omit.providers["gateway"].models["kimi-k3"],
    );
    let request = model_request_from_prompt_plan(route, &model, &build.prompt_plan, &[]).unwrap();
    let body: serde_json::Value =
        serde_json::from_slice(&route.binding.prepare_request(&request).unwrap().body).unwrap();
    assert!(body.get("max_completion_tokens").is_none());
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(route.output_limit, Some(1_048_576));
}

#[test]
fn auto_inherits_explicit_capabilities_without_overwriting_false() {
    let config = load(
        r#"
[providers.gateway.capabilities]
input_images = false
reasoning = false
[providers.gateway.models.kimi-k3.capabilities]
input_images = "auto"
reasoning = "auto"
"#,
    );
    let route = config.runtime_catalog.route("gateway", "kimi-k3").unwrap();
    assert!(!route.capabilities.input_images);
    assert!(!route.capabilities.reasoning);
    assert!(route.generation_defaults.reasoning_effort.is_none());
    assert_eq!(config.active_route(), ModelRoute::new("gateway", "kimi-k3"));
}

#[test]
fn capacity_and_output_choice_are_independent() {
    let config = load(
        r#"
[providers.gateway.models.kimi-k3]
output_limit = 16384
[providers.gateway.models.kimi-k3.generation]
max_output_tokens = 2048
"#,
    );
    let route = config.runtime_catalog.route("gateway", "kimi-k3").unwrap();
    assert_eq!(route.output_limit, Some(16384));
    assert_eq!(route.generation_defaults.max_output_tokens, Some(2048));
    assert!(!route.output_auto);
}

#[test]
fn explicit_controls_take_precedence_over_automatic_parameters() {
    for (model_id, settings, expected) in [
        (
            "gpt-5.5",
            "protocol = \"responses\"\ngeneration.reasoning_effort = \"omit\"\ngeneration.reasoning_summary = \"concise\"",
            "summary",
        ),
        (
            "deepseek-v4-pro-0813",
            "generation.reasoning_effort = \"none\"",
            "disabled",
        ),
        (
            "qwen4-max",
            "[providers.gateway.protocol_settings.qwen]\nthinking_budget = 4096",
            "budget",
        ),
        (
            "gpt-5.5",
            "[providers.gateway.capabilities]\nparallel_tool_calls = true\n[providers.gateway.generation]\nparallel_tool_calls = false",
            "parallel",
        ),
        (
            "gpt-5.5",
            "[providers.gateway.capabilities]\nmax_output_tokens = false",
            "output",
        ),
    ] {
        let text = format!(
            r#"config_version=1
[providers.gateway]
base_url="https://example.com/v1"
auth.type="none"
model="{model_id}"
{settings}
"#
        );
        let config = AppConfig::load_from_str_at_path(Path::new("letcode.toml"), &text).unwrap();
        let route = config.runtime_catalog.route("gateway", model_id).unwrap();
        let mut metadata = crate::agent::request_builder::ModelRequestMetadata::from(
            &config.providers["gateway"].models[model_id],
        );
        let history = [HistoryItem::UserMessage {
            content: UserMessageContent::new("Hello", vec![]),
        }];
        let build = build_test_request(TestRequestBuilderInput {
            model_id,
            model: metadata.clone(),
            prelude: &[],
            history: &history,
            tools: &[],
            protected_start_index: 0,
        })
        .unwrap();
        if expected == "budget" {
            assert!(metadata.reasoning_effort.is_none());
            metadata.service_tier = crate::model::service_tier::off_for_fast_mode(route);
            assert!(metadata.service_tier.is_none());
        }
        let request =
            model_request_from_prompt_plan(route, &metadata, &build.prompt_plan, &[]).unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(&route.binding.prepare_request(&request).unwrap().body).unwrap();
        match expected {
            "disabled" => {
                assert_eq!(body["thinking"]["type"], "disabled");
                assert!(body.get("reasoning_effort").is_none());
                assert!(
                    route
                        .generation_defaults
                        .reasoning_efforts
                        .iter()
                        .any(|effort| effort == "none")
                );
            }
            "budget" => {
                assert_eq!(body["thinking_budget"], 4096);
                assert!(body.get("reasoning_effort").is_none());
            }
            "parallel" => assert_eq!(body["parallel_tool_calls"], false),
            "output" => assert!(body.get("max_completion_tokens").is_none()),
            "summary" => assert_eq!(body["reasoning"], serde_json::json!({"summary": "concise"})),
            _ => unreachable!(),
        }
    }
}

#[test]
fn protocol_overrides_consume_only_the_selected_protocol_settings() {
    let config = load(
        r#"protocol = "responses"
protocol_settings.responses.async_tools = ["lookup"]
[providers.gateway.models.kimi-k3]
protocol = "completions"
[providers.gateway.models.other]
"#,
    );
    assert!(
        config
            .runtime_catalog
            .route("gateway", "kimi-k3")
            .unwrap()
            .async_tools
            .is_empty()
    );
    assert!(
        config
            .runtime_catalog
            .route("gateway", "other")
            .unwrap()
            .async_tools
            .contains("lookup")
    );
}

#[test]
fn explicit_effort_choices_bound_the_automatic_default() {
    let config = load("generation.reasoning_efforts = [\"low\", \"high\"]");
    let route = config.runtime_catalog.route("gateway", "kimi-k3").unwrap();
    assert_eq!(route.generation_defaults.reasoning_effort, None);
    assert_eq!(route.generation_defaults.reasoning_efforts, ["low", "high"]);
}

#[test]
fn persistent_reasoning_is_selected_by_model_and_protocol() {
    let config = |model: &str, extra: &str| {
        AppConfig::load_from_str_at_path(
            Path::new("letcode.toml"),
            &format!(
                r#"
config_version = 1
[providers.gateway]
base_url = "https://example.com/v1"
api_key = "test-key"
protocol = "responses"
model = "{model}"
{extra}
"#
            ),
        )
        .unwrap()
    };
    let astra = "gpt-6.3-astra";
    for (name, settings, active) in [
        (astra, "", true),
        ("gpt-6-astra", "", false),
        (astra, "generation.reasoning_efforts = [\"high\"]", false),
        (astra, "capabilities.reasoning = false", false),
    ] {
        let loaded = config(name, settings);
        let model = crate::agent::request_builder::ModelRequestMetadata::from(
            &loaded.providers["gateway"].models[name],
        );
        assert_eq!(
            model
                .selectable_reasoning_efforts()
                .iter()
                .any(|v| v.as_str() == "persistent"),
            active,
            "{name} {settings}"
        );
        assert!(model.reasoning_effort.is_none());
    }
    let enabled = config(astra, "generation.reasoning_effort = \"persistent\"");
    let route = enabled.runtime_catalog.route("gateway", astra).unwrap();
    let model = crate::agent::request_builder::ModelRequestMetadata::from(
        &enabled.providers["gateway"].models[astra],
    );
    let build = build_test_request(TestRequestBuilderInput {
        model_id: astra,
        model: model.clone(),
        prelude: &[PromptMessage::system("Help")],
        history: &[HistoryItem::UserMessage {
            content: UserMessageContent::new("Hi", vec![]),
        }],
        tools: &[],
        protected_start_index: 0,
    })
    .unwrap();
    let request = model_request_from_prompt_plan(route, &model, &build.prompt_plan, &[]).unwrap();
    let body: serde_json::Value =
        serde_json::from_slice(&route.binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(
        body["reasoning"]["experimental"]["persistent"]["deadline"],
        "24h"
    );
    assert!(body["reasoning"].get("effort").is_none());
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["type"] == "clock")
    );
}
