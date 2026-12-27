use super::*;
use crate::configuration::{AppConfig, initialize_chatgpt};
use crate::model::{MessageRole, ModelMessage, ModelRequestInput, ResponseMode, ToolDefinition};
use std::collections::HashMap;

#[tokio::test]
async fn pasted_callback_must_belong_to_this_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let login = Login::start(dir.path(), None).await.unwrap();
    let url = reqwest::Url::parse(&login.url).unwrap();
    let params = url.query_pairs().collect::<HashMap<_, _>>();
    let callback = login.callback();
    let uri = &params["redirect_uri"];
    let state = &params["state"];
    assert!(
        callback
            .paste(&format!("{uri}?code=x&state=wrong"))
            .is_err()
    );
    assert!(
        callback
            .paste(&format!("{uri}/other?code=x&state={state}"))
            .is_err()
    );
    assert!(
        callback
            .paste(&format!("https://example.com/?state={state}&code=x"))
            .is_err()
    );
    callback
        .paste(&format!("{uri}?error=access_denied&state={state}"))
        .unwrap();
    assert_eq!(
        login.finish().await.unwrap_err().to_string(),
        "chatgpt.denied"
    );
    let next = Login::start(dir.path(), None).await.unwrap();
    let next_url = reqwest::Url::parse(&next.url).unwrap();
    let new = next_url.query_pairs().collect::<HashMap<_, _>>();
    assert_eq!(params["ext_agent_host_id"], new["ext_agent_host_id"]);
    assert_ne!(params["code_challenge"], new["code_challenge"]);
}

#[tokio::test]
async fn loopback_and_manual_sign_in_use_the_same_account_binding() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::new(dir.path(), "test-id");
    account
        .save_login(
            protocol::Identity {
                sub: "user".into(),
                email: None,
            },
            protocol::Tokens {
                access_token: "temporary".into(),
                refresh_token: Some("renew".into()),
                id_token: None,
                scope: Some(PLAN_SCOPE.into()),
                expires_in: 3600,
            },
        )
        .await
        .unwrap();
    let login = Login::start(dir.path(), Some(account.id.clone()))
        .await
        .unwrap();
    let url = reqwest::Url::parse(&login.url).unwrap();
    let params = url.query_pairs().collect::<HashMap<_, _>>();
    assert_eq!(params["client_id"], "test-id");
    let task = tokio::spawn(login.finish());
    let response = protocol::client()
        .unwrap()
        .get(format!(
            "{}?code=test&state={}&client_id=wrong",
            params["redirect_uri"], params["state"]
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        task.await.unwrap().unwrap_err().to_string(),
        "chatgpt.account_changed"
    );
    assert_eq!(account.access_token().await.unwrap(), "temporary");
}

#[test]
fn chatgpt_setup_uses_the_plan_wire_format_and_rejects_endpoint_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("letcode.toml");
    initialize_chatgpt(&path, "test-id", "gpt-5.5").unwrap();
    let config = AppConfig::load_from_path(&path).unwrap();
    let route = config.runtime_catalog.route("chatgpt", "gpt-5.5").unwrap();
    assert!(config.providers["chatgpt"].has_credentials());
    assert!(route.auth.credential.is_none());
    let mut input = ModelRequestInput::new(
        "gpt-5.5",
        vec![ModelMessage::text(MessageRole::User, "hello")],
    );
    let helper = route.binding.prepare_request(&input).unwrap();
    let helper: serde_json::Value = serde_json::from_slice(&helper.body).unwrap();
    assert!(helper.get("tools").is_none());
    input.tools.push(ToolDefinition::new(
        "lookup",
        "lookup",
        serde_json::json!({"type":"object"}),
    ));
    let req = route.binding.prepare_request(&input).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(req.url, "https://api.openai.com/v1/responses");
    assert_eq!(req.response_mode, ResponseMode::Sse);
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["tools"][0]["type"], "namespace");
    assert_eq!(body["tools"][0]["tools"][0]["name"], "lookup");
    assert_eq!(
        body["tools"][1],
        serde_json::json!({"type":"web_search", "external_web_access":true})
    );
    assert!(route.generation_defaults.max_output_tokens.is_none());
    let source = std::fs::read_to_string(&path).unwrap();
    for text in [
        source.replace(API, "https://example.org/v1"),
        format!("{source}\n[providers.chatgpt.endpoints.responses]\npath='https://example.org'\n"),
    ] {
        assert!(AppConfig::load_from_str_at_path(&path, &text).is_err());
    }
}
