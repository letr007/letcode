use super::*;
use crate::model::{PreparedPromptUnitInspection, ProtocolRegistry, RuntimeConfig};

#[test]
fn websocket_selection_uses_model_setting_and_responses_protocol() {
    for (protocol, enabled, model, model_override, expected) in [
        ("responses", true, "gpt-5.5", None, true),
        ("responses", false, "gpt-5.5", None, false),
        ("completions", true, "gpt-5.5", None, false),
        ("anthropic", true, "gpt-5.5", None, false),
        ("responses", true, "glm-5.3-flash", None, true),
        ("responses", false, "glm-5.3-flash", None, false),
        ("responses", true, "deepseek-v4-flash", None, true),
        ("responses", true, "alias", Some("gpt-5.5"), true),
        ("responses", false, "alias", Some("gpt-5.5"), false),
        ("responses", true, "gpt-5.5", Some("glm-5.3-flash"), true),
    ] {
        let override_setting = model_override
            .map(|value| format!("model_override = {value:?}"))
            .unwrap_or_default();
        let config = RuntimeConfig::from_toml(&format!(
            r#"active_provider = "aggregator"
[providers.aggregator]
protocol = "{protocol}"
default_model = "{model}"
[providers.aggregator.auth]
type = "none"
[providers.aggregator.endpoints]
base_url = "https://example.invalid/v1"
[providers.aggregator.models."{model}"]
{override_setting}
[providers.aggregator.models."{model}".transport]
websocket = {enabled}
"#
        ))
        .unwrap()
        .resolve(&ProtocolRegistry::builtins())
        .unwrap();
        let route = config.route("aggregator", model).unwrap();
        assert_eq!(
            ModelTurnContext::new(route, None, None).responses.is_some(),
            expected,
            "protocol={protocol}, websocket={enabled}, model={model}, wire_model={}",
            route.model_override,
        );
    }
}

fn inspection(units: Vec<(&str, &[&str])>) -> PreparedRequestInspection {
    PreparedRequestInspection {
        request_shape: vec![1],
        prompt_units: units
            .into_iter()
            .map(|(kind, ids)| PreparedPromptUnitInspection {
                identity: serde_json::json!({"type": kind}).to_string().into_bytes(),
                semantic_segment_ids: ids.iter().map(|id| (*id).to_string()).collect(),
            })
            .collect(),
        cache: Default::default(),
    }
}

fn source(id: &str) -> Option<ModelPromptSource> {
    let (kind, start_sequence, end_sequence) = match id {
        "assistant" => (ModelPromptSourceKind::Assistant, 10, 10),
        "crossing" => (ModelPromptSourceKind::Assistant, 10, 11),
        "tool" => (ModelPromptSourceKind::ToolOutput, 11, 12),
        "continuation" => (ModelPromptSourceKind::InternalContinuation, 13, 13),
        _ => return None,
    };
    Some(ModelPromptSource {
        kind,
        start_sequence,
        end_sequence,
    })
}

#[test]
fn websocket_incremental_boundary_skips_committed_assistant_units() {
    let previous = inspection(vec![("instructions", &["system"]), ("message", &["user"])]);
    let mut current = previous.clone();
    for (id, expected) in [
        ("assistant", None),
        ("assistant", None),
        ("tool", Some(4)),
        ("continuation", Some(4)),
    ] {
        current
            .prompt_units
            .extend(inspection(vec![("message", &[id])]).prompt_units);
        assert_eq!(
            incremental_prompt_unit_start(&current, &previous, 10, source),
            expected
        );
    }
    let mut current = previous.clone();
    current
        .prompt_units
        .extend(inspection(vec![("message", &["continuation"])]).prompt_units);
    assert_eq!(
        incremental_prompt_unit_start(&current, &previous, 10, source),
        Some(2)
    );
}

#[test]
fn websocket_requires_the_same_prefix_and_ordered_client_sources() {
    let previous = inspection(vec![("instructions", &["system"]), ("message", &["user"])]);
    let changed = inspection(vec![
        ("instructions", &["changed"]),
        ("message", &["user"]),
        ("message", &["tool"]),
    ]);
    assert_eq!(
        incremental_prompt_unit_start(&changed, &previous, 10, source),
        None
    );
    for suffix in [
        vec![
            ("message", &["assistant"][..]),
            ("message", &["missing"][..]),
        ],
        vec![("message", &["crossing"][..]), ("message", &["tool"][..])],
        vec![("message", &["tool"][..]), ("message", &["assistant"][..])],
        vec![("message", &["tool"][..]), ("message", &["tool"][..])],
        vec![
            ("message", &["assistant", "other"][..]),
            ("message", &["tool"][..]),
        ],
    ] {
        let mut current = previous.clone();
        current.prompt_units.extend(inspection(suffix).prompt_units);
        assert_eq!(
            incremental_prompt_unit_start(&current, &previous, 10, source),
            None
        );
    }
}
