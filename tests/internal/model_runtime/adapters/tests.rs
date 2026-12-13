use super::anthropic::AnthropicAdapter;
use super::completions::CompletionsAdapter;
use super::google::GoogleAdapter;
use super::responses::ResponsesAdapter;
use super::*;
use crate::model_runtime::*;
use serde_json::Value;
use std::sync::Arc;

pub(crate) fn identity(flavor: &str) -> BindingIdentity {
    BindingIdentity::new(
        ProtocolId::new("responses").unwrap(),
        crate::model_runtime::ProfileIdentity::new(flavor).unwrap(),
        crate::model_runtime::RouteIdentity::new("route").unwrap(),
    )
}

pub(crate) fn binding(
    flavor: &str,
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Arc<dyn ProtocolBinding> {
    ResponsesAdapter::new()
        .bind(ProtocolBindInput::new(
            identity(flavor),
            "https://example.invalid/v1/responses",
            BindingFlavor::new(flavor).unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

pub(crate) fn anthropic_binding(settings: &str) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
    let (capabilities, generation) = all_support();
    anthropic_binding_with(settings, capabilities, generation)
}

pub(crate) fn anthropic_binding_with(
    settings: &str,
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
    let settings = toml::from_str::<toml::Value>(settings).unwrap();
    AnthropicAdapter::new().bind(ProtocolBindInput::new(
        BindingIdentity::new(
            ProtocolId::new("anthropic").unwrap(),
            crate::model_runtime::ProfileIdentity::new("anthropic-profile").unwrap(),
            crate::model_runtime::RouteIdentity::new("route").unwrap(),
        ),
        "https://example.invalid/v1/messages",
        BindingFlavor::new("standard").unwrap(),
        crate::model_runtime::ProfileSettings::default(),
        crate::model_runtime::ProtocolSettings::new(settings),
        capabilities,
        generation,
    ))
}

pub(crate) fn completions_binding(flavor: &str) -> Arc<dyn ProtocolBinding> {
    let (capabilities, generation) = all_support();
    completions_binding_with(flavor, capabilities, generation)
}

pub(crate) fn completions_binding_with(
    flavor: &str,
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Arc<dyn ProtocolBinding> {
    CompletionsAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("completions").unwrap(),
                crate::model_runtime::ProfileIdentity::new(flavor).unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://example.invalid/v1/chat/completions",
            BindingFlavor::new(flavor).unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

pub(crate) fn all_support() -> (RouteCapabilities, GenerationSupport) {
    (
        RouteCapabilities {
            tools: true,
            parallel_tool_calls: true,
            reasoning: true,
            input_images: true,
            input_pdf: true,
            service_tier: true,
        },
        GenerationSupport {
            temperature: true,
            top_p: true,
            max_output_tokens: true,
            stop_sequences: true,
            reasoning: true,
            reasoning_summary: true,
            text_verbosity: true,
            parallel_tool_calls: true,
            service_tier: true,
            structured_output: None,
        },
    )
}

pub(super) fn sse(event: &str, data: &str) -> Vec<u8> {
    format!("event: {event}\ndata: {data}\n\n").into_bytes()
}

#[test]
fn registry_uses_real_responses_and_validation_only_placeholders() {
    let registry = crate::model_runtime::ProtocolRegistry::builtins();
    let responses = registry.lookup_str("responses").unwrap();
    let (capabilities, generation) = all_support();
    let binding = responses
        .bind(ProtocolBindInput::new(
            identity("standard"),
            "https://example.invalid/responses",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap();
    assert_eq!(binding.replay_scope(), ReplayScope::Profile);
    let completions_binding = registry
        .lookup_str("completions")
        .unwrap()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("completions").unwrap(),
                crate::model_runtime::ProfileIdentity::new("standard").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://example.invalid/completions",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            RouteCapabilities::default(),
            GenerationSupport::default(),
        ))
        .unwrap();
    assert!(
        completions_binding
            .prepare_request(&ModelRequestInput::new("m", vec![]))
            .is_ok()
    );
    assert_eq!(completions_binding.replay_scope(), ReplayScope::None);
    let anthropic_binding = registry
        .lookup_str("anthropic")
        .unwrap()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("anthropic").unwrap(),
                crate::model_runtime::ProfileIdentity::new("standard").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://example.invalid/messages",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            RouteCapabilities::default(),
            GenerationSupport {
                max_output_tokens: true,
                ..Default::default()
            },
        ))
        .unwrap();
    let mut request = ModelRequestInput::new("m", vec![]);
    request.generation.max_output_tokens = Some(2048);
    assert!(anthropic_binding.prepare_request(&request).is_ok());
}

#[test]
fn bind_rejects_non_responses_flavors() {
    let (capabilities, generation) = all_support();
    let result = ResponsesAdapter::new().bind(ProtocolBindInput::new(
        identity("vendor"),
        "https://example.invalid/responses",
        BindingFlavor::new("vendor").unwrap(),
        crate::model_runtime::ProfileSettings::default(),
        crate::model_runtime::ProtocolSettings::default(),
        capabilities,
        generation,
    ));
    let error = match result {
        Ok(_) => panic!("unsupported flavor must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.code.as_deref(), Some("unsupported_responses_flavor"));
}

#[test]
fn tool_schema_projection_degrades_what_a_protocol_cannot_express() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "choice": {"type": "string", "minLength": 1, "maxLength": 10},
            "tags": {
                "type": "array",
                "minItems": 2,
                "maxItems": 3,
                "items": {"type": "string"}
            }
        },
        "oneOf": [{"required": ["choice"]}, {"required": ["tags"]}],
        "required": ["choice"]
    });

    let anthropic = crate::model_runtime::tool_schema::project(
        &schema,
        crate::model_runtime::tool_schema::ToolSchemaDialect::Anthropic,
    );
    assert!(anthropic.get("oneOf").is_none());
    assert!(anthropic["description"].as_str().unwrap().contains("oneOf"));
    assert!(anthropic["properties"]["choice"].get("minLength").is_none());
    assert!(
        anthropic["properties"]["choice"]["description"]
            .as_str()
            .unwrap()
            .contains("minLength: 1")
    );
    assert!(anthropic["properties"]["tags"].get("maxItems").is_none());

    let openai = crate::model_runtime::tool_schema::project(
        &schema,
        crate::model_runtime::tool_schema::ToolSchemaDialect::OpenAiStrict,
    );
    assert_eq!(openai["properties"]["choice"]["minLength"], 1);
    assert_eq!(openai["properties"]["tags"]["maxItems"], 3);
    assert!(openai.get("oneOf").is_none());
}

#[test]
fn tool_definitions_follow_protocol_contracts() {
    let mut input =
        ModelRequestInput::new("model", vec![ModelMessage::text(MessageRole::User, "hi")]);
    input.tools = crate::tool::ToolRegistry::default_tools()
        .specs()
        .into_iter()
        .map(|tool| ToolDefinition {
            name: tool.name,
            description: tool.description,
            parameters: tool.parameters,
            strict: tool.strict,
            async_call: false,
        })
        .collect();
    assert!(input.tools.iter().filter(|tool| tool.strict).count() > 20);
    let mut external = ToolDefinition::new(
        "mcp__tool",
        "External",
        serde_json::json!({"type": "object"}),
    );
    external.strict = false;
    input.tools.push(external);
    input.cache.enabled = true;
    input.generation.max_output_tokens = Some(2048);

    let (capabilities, generation) = all_support();
    for (protocol, adapter) in [
        ("anthropic", anthropic_binding("").unwrap()),
        ("completions", completions_binding("standard")),
        ("responses", binding("standard", capabilities, generation)),
    ] {
        let prepared = adapter.prepare_request(&input).unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), input.tools.len());
        for (index, (wire, tool)) in tools.iter().zip(&input.tools).enumerate() {
            if protocol == "anthropic" {
                assert!(wire.get("strict").is_none());
                assert_eq!(wire["name"], tool.name);
                assert_eq!(wire["description"], tool.description);
                assert!(wire["input_schema"].is_object());
                assert_eq!(
                    wire.get("cache_control").is_some(),
                    index + 1 == tools.len()
                );
            } else {
                let function = if protocol == "completions" {
                    &wire["function"]
                } else {
                    wire
                };
                assert_eq!(function["name"], tool.name);
                assert_eq!(function["strict"], tool.strict);
            }
        }
    }
}

pub(crate) fn structured_schema() -> crate::model_runtime::StructuredOutputSchema {
    crate::model_runtime::StructuredOutputSchema {
        name: "demo".into(),
        strict: true,
        schema: serde_json::json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"],
            "additionalProperties": false
        }),
    }
}

pub(crate) fn structured_request() -> ModelRequestInput {
    let mut request = ModelRequestInput::new(
        "structured",
        vec![ModelMessage::text(MessageRole::User, "hello")],
    );
    request.generation.structured_output = Some(
        crate::model_runtime::StructuredOutput::JsonSchema(structured_schema()),
    );
    request
}

#[test]
fn structured_output_maps_to_each_protocol_contract() {
    let (capabilities, mut generation) = all_support();
    generation.structured_output = Some(crate::model_runtime::StructuredOutputSupport::JsonSchema);
    let mut request = structured_request();

    request.generation.max_output_tokens = Some(2048);
    let responses = binding("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&responses.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["text"]["format"]["type"], "json_schema");
    assert_eq!(body["text"]["format"]["name"], "demo");
    assert_eq!(body["text"]["format"]["strict"], true);

    let completions =
        completions_binding_with("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&completions.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["name"], "demo");
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);

    let anthropic = anthropic_binding_with(
        r#"anthropic_thinking = { mode = "adaptive" }"#,
        capabilities.clone(),
        generation.clone(),
    )
    .unwrap();
    let body: Value =
        serde_json::from_slice(&anthropic.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert!(body["output_config"].get("effort").is_none());
    assert_eq!(
        body["output_config"]["format"]["schema"],
        structured_schema().schema
    );
    assert!(body["output_config"]["format"].get("name").is_none());
    assert!(body["output_config"]["format"].get("strict").is_none());

    let google = google_binding_with(capabilities, generation);
    let body: Value =
        serde_json::from_slice(&google.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(
        body["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert_eq!(
        body["generationConfig"]["responseFormat"]["text"]["schema"],
        structured_schema().schema
    );
    assert_eq!(
        body["generationConfig"]["responseFormat"]["text"]["mimeType"],
        "APPLICATION_JSON"
    );
    assert!(body["generationConfig"].get("responseJsonSchema").is_none());
    assert!(body["generationConfig"].get("responseSchema").is_none());
}

#[test]
fn json_object_maps_to_text_and_response_format_and_anthropic_rejects_it() {
    let (capabilities, mut generation) = all_support();
    generation.structured_output = Some(crate::model_runtime::StructuredOutputSupport::JsonObject);
    let mut request = ModelRequestInput::new(
        "structured",
        vec![ModelMessage::text(MessageRole::User, "hello")],
    );
    request.generation.structured_output = Some(crate::model_runtime::StructuredOutput::JsonObject);

    request.generation.max_output_tokens = Some(2048);
    let responses = binding("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&responses.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["text"]["format"]["type"], "json_object");

    let completions =
        completions_binding_with("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&completions.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["response_format"]["type"], "json_object");

    let google = google_binding_with(capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&google.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(
        body["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert!(body["generationConfig"].get("responseJsonSchema").is_none());
    assert!(body["generationConfig"].get("responseSchema").is_none());
    assert!(body["generationConfig"].get("responseFormat").is_none());

    let anthropic = anthropic_binding_with("", capabilities, generation).unwrap();
    let error = anthropic.prepare_request(&request).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("unsupported_request_field"));
}

#[test]
fn structured_output_requires_a_declared_capability() {
    let (capabilities, generation) = all_support();
    let request = structured_request();
    let prepared = [
        binding("standard", capabilities.clone(), generation.clone()).prepare_request(&request),
        completions_binding_with("standard", capabilities.clone(), generation.clone())
            .prepare_request(&request),
        anthropic_binding_with("", capabilities, generation)
            .unwrap()
            .prepare_request(&request),
    ];
    for result in prepared {
        let error = result.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("unsupported_request_field"));
    }
}

#[test]
fn openai_cache_keys_never_exceed_64_chars() {
    let completions = completions_binding("standard");
    let mut comp_req = ModelRequestInput::new(
        "chat-model",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    comp_req.cache.enabled = true;
    comp_req.cache.namespace = Some("x".repeat(64));
    let comp_body: Value =
        serde_json::from_slice(&completions.prepare_request(&comp_req).unwrap().body).unwrap();
    let comp_key = comp_body["prompt_cache_key"].as_str().unwrap();
    assert!(comp_key.len() <= 64);

    let mut short_req = comp_req.clone();
    short_req.cache.namespace = Some("chat".into());
    let short_body: Value =
        serde_json::from_slice(&completions.prepare_request(&short_req).unwrap().body).unwrap();
    let short_key = short_body["prompt_cache_key"].as_str().unwrap();
    assert!(short_key.len() <= 64);
    assert!(short_key.starts_with("chat:standard:route:"));

    let (capabilities, generation) = all_support();
    let responses = binding("standard", capabilities, generation);
    let mut resp_req = ModelRequestInput::new(
        "gpt-responses",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    resp_req.cache.enabled = true;
    resp_req.cache.namespace = Some("n".repeat(64));
    let resp_body: Value =
        serde_json::from_slice(&responses.prepare_request(&resp_req).unwrap().body).unwrap();
    let resp_key = resp_body["prompt_cache_key"].as_str().unwrap();
    assert!(resp_key.len() <= 64);
}

pub(crate) fn google_binding() -> Arc<dyn ProtocolBinding> {
    let (capabilities, generation) = all_support();
    google_binding_with(capabilities, generation)
}

pub(crate) fn google_binding_with(
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Arc<dyn ProtocolBinding> {
    GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                crate::model_runtime::ProfileIdentity::new("google-profile").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

#[test]
fn pdf_capability_gating_and_omission_notices_across_protocols() {
    let mut request = ModelRequestInput::new(
        "test-model",
        vec![
            ModelMessage {
                role: MessageRole::User,
                content: vec![
                    ContentPart::Text("read this".into()),
                    ContentPart::File {
                        filename: "spec.pdf".into(),
                        media_type: "application/pdf".into(),
                        data: b"%PDF-1.4\nbody".to_vec(),
                    },
                ],
            },
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![ContentPart::ToolCall {
                    id: "call_1".into(),
                    name: "fs__read".into(),
                    arguments: serde_json::json!({ "path": "doc.pdf" }),
                }],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call_1".into(),
                    content: vec![
                        ContentPart::Text("{\"kind\":\"pdf\"}".into()),
                        ContentPart::File {
                            filename: "doc.pdf".into(),
                            media_type: "application/pdf".into(),
                            data: b"%PDF-1.4\ntool".to_vec(),
                        },
                    ],
                }],
            },
        ],
    );
    request.generation.max_output_tokens = Some(1024);

    for input_pdf in [true, false] {
        let (mut capabilities, generation) = all_support();
        capabilities.input_pdf = input_pdf;
        let bindings: Vec<(&str, Arc<dyn ProtocolBinding>)> = vec![
            (
                "responses",
                binding("standard", capabilities.clone(), generation.clone()),
            ),
            (
                "completions",
                completions_binding_with("standard", capabilities.clone(), generation.clone()),
            ),
            (
                "anthropic",
                anthropic_binding_with("", capabilities.clone(), generation.clone()).unwrap(),
            ),
            ("google", google_binding_with(capabilities, generation)),
        ];

        for (name, adapter) in bindings {
            let body = String::from_utf8(adapter.prepare_request(&request).unwrap().body).unwrap();
            if input_pdf {
                assert!(
                    !body.contains("Attachment omitted"),
                    "{name} unexpectedly omitted PDF when input_pdf=true: {body}"
                );
                assert!(
                    body.contains("JVBERi0xLjQK"),
                    "{name} did not encode base64 PDF payload when input_pdf=true: {body}"
                );
            } else {
                assert!(
                    body.contains("Attachment omitted: spec.pdf (application/pdf)"),
                    "{name} did not include user PDF omission notice: {body}"
                );
                assert!(
                    body.contains("Attachment omitted: doc.pdf (application/pdf)"),
                    "{name} did not include tool PDF omission notice: {body}"
                );
                assert!(
                    !body.contains("JVBERi0xLjQK"),
                    "{name} leaked base64 PDF payload when input_pdf=false: {body}"
                );
            }
        }
    }
}
