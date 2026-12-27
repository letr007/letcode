use serde_json::json;

use super::{Listing, RemoteModel, parse_page};

fn model(id: &str, display_name: Option<&str>) -> RemoteModel {
    RemoteModel {
        id: id.to_string(),
        display_name: display_name.map(str::to_string),
    }
}

#[test]
fn listing_pages_follow_each_protocol_shape_and_cursor() {
    let mut out = Vec::new();
    let next = parse_page(
        Listing::Anthropic,
        &json!({"data": [{"id": "claude-a", "display_name": "Claude A"}], "has_more": true, "last_id": "claude-a"}),
        &mut out,
    )
    .unwrap();
    assert_eq!(next.as_deref(), Some("claude-a"));
    let next = parse_page(
        Listing::Google,
        &json!({"models": [{"name": "models/gemini-x", "displayName": "Gemini X"}]}),
        &mut out,
    )
    .unwrap();
    assert_eq!(next, None);
    let next = parse_page(
        Listing::OpenAi,
        &json!({"data": [{"id": "gpt-y"}], "has_more": true, "last_id": "gpt-y"}),
        &mut out,
    )
    .unwrap();
    assert_eq!(next, None);
    assert_eq!(
        out,
        [
            model("claude-a", Some("Claude A")),
            model("gemini-x", Some("Gemini X")),
            model("gpt-y", None),
        ]
    );
    assert!(parse_page(Listing::OpenAi, &json!({"models": []}), &mut out).is_err());
}
