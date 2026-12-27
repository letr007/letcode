use super::*;

#[test]
fn committed_schema_matches_rust_authorities() {
    let rendered = apply_all(SCHEMA_JSON).expect("render schema").0;
    assert_eq!(rendered, SCHEMA_JSON);
}

#[test]
fn subagents_editor_schema_exposes_modes_and_defaults() {
    assert_eq!(
        super::super::field_enum(&["subagents", "mode"]),
        Some(vec!["expert".to_string(), "swarm".to_string()])
    );
    assert_eq!(
        super::super::default_value(&["subagents", "mode"])
            .unwrap()
            .as_str(),
        Some("expert")
    );
    let schema: Value = serde_json::from_str(SCHEMA_JSON).unwrap();
    assert_eq!(
        schema["properties"]["subagents"]["$ref"],
        "#/definitions/subagents"
    );
    assert_eq!(
        schema["definitions"]["subagents"]["additionalProperties"],
        false
    );
    assert_eq!(
        schema["definitions"]["subagents"]["not"],
        json!({ "required": ["max_concurrent", "max_descendants"] })
    );
    let timeout = &schema["definitions"]["subagents"]["properties"]["run_timeout_secs"];
    assert!(timeout.get("default").is_none());
    assert_eq!(timeout["type"], "integer");
    assert_eq!(timeout["minimum"], 1);
    for (field, expected) in [
        ("max_depth", 3),
        ("max_concurrent", 16),
        ("max_pending_messages", 16),
        ("max_message_bytes", 16384),
    ] {
        assert_eq!(
            super::super::default_value(&["subagents", field])
                .unwrap()
                .as_integer(),
            Some(expected),
            "{field}"
        );
        assert_eq!(
            schema["definitions"]["subagents"]["properties"][field]["minimum"],
            1
        );
        assert_eq!(
            schema["definitions"]["subagents"]["properties"][field]["type"],
            "integer"
        );
    }
}

#[test]
fn schema_matches_current_raw_config_shape() {
    let schema: Value = serde_json::from_str(SCHEMA_JSON).unwrap();
    assert_eq!(schema["required"], json!(["config_version", "providers"]));
    assert_eq!(schema["properties"]["config_version"]["const"], 1);

    let provider = &schema["definitions"]["provider"];
    assert!(provider.get("required").is_none());
    assert!(provider["properties"].get("default_model").is_none());
    assert_eq!(
        provider["properties"]["capabilities"]["$ref"],
        "#/definitions/capabilities"
    );

    let model = &schema["definitions"]["model"]["properties"];
    assert!(model.get("strategy").is_none());
    assert!(model["context_window"].get("default").is_none());
    assert!(model.get("input_limit").is_some());
    assert!(model.get("output_limit").is_some());
    assert!(model.get("metadata_model").is_some());

    let capabilities = &schema["definitions"]["capabilities"]["properties"];
    assert_eq!(capabilities["tools"]["enum"], json!(["auto", true, false]));
    assert_eq!(capabilities["tools"]["default"], "auto");
    assert!(capabilities.get("tool_result_images").is_none());
    assert!(capabilities.get("priority_service").is_none());

    let generation = &schema["definitions"]["generation"]["properties"];
    assert!(generation.get("async_tools").is_none());
    assert_eq!(
        generation["service_tier"]["enum"],
        json!([
            "default",
            "auto",
            "priority",
            "flex",
            "fast",
            "ultrafast",
            "standby"
        ])
    );

    let settings = &schema["definitions"]["protocolSettings"]["properties"];
    assert!(settings.get("include_usage").is_none());
    assert_eq!(
        settings["responses"]["properties"]["async_tools"]["type"],
        "array"
    );
    assert_eq!(
        settings["qwen"]["properties"]["thinking_budget"]["minimum"],
        0
    );
    assert!(
        settings["glm"]["properties"]
            .get("clear_thinking")
            .is_some()
    );
}

#[test]
fn inserts_default_before_description_and_appends_inline() {
    let multiline = "{\n  \"a\": {\n    \"type\": \"integer\",\n    \"description\": \"x\"\n  }\n}";
    assert_eq!(
        inject(multiline, &["a"], &Injection::Default(json!(60))).expect("inject"),
        "{\n  \"a\": {\n    \"type\": \"integer\",\n    \"default\": 60,\n    \"description\": \"x\"\n  }\n}"
    );

    let inline = "{ \"a\": { \"type\": \"integer\", \"minimum\": 1 } }";
    assert_eq!(
        inject(inline, &["a"], &Injection::Default(json!(262144))).expect("inject"),
        "{ \"a\": { \"type\": \"integer\", \"minimum\": 1, \"default\": 262144 } }"
    );
}

#[test]
fn leaves_matching_members_untouched() {
    let text = "{\n  \"a\": {\n    \"enum\": [\"x\", \"y\"]\n  }\n}";
    assert_eq!(
        inject(
            text,
            &["a"],
            &Injection::Enum(vec!["x".to_string(), "y".to_string()])
        )
        .expect("inject"),
        text
    );
}
