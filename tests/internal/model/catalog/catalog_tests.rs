use super::*;

fn metadata_snapshot(models: &str) -> String {
    format!(
        r#"{{
            "schema_version": 1,
            "source": {{
                "name": "test",
                "license": "MIT",
                "retrieved_at": "test",
                "models_url": "test",
                "api_url": "test",
                "v2_providers": []
            }},
            "models": [{models}]
        }}"#
    )
}

#[test]
fn builtin_uses_official_aliases_only() {
    let catalog = Catalog::builtin();

    let kimi = catalog.lookup("kimi-k3").expect("official short alias");
    assert_eq!(kimi.id, "moonshotai/kimi-k3");
    assert_eq!(
        catalog
            .lookup("moonshotai/kimi-k3")
            .expect("canonical id")
            .id,
        kimi.id
    );
    assert!(catalog.lookup("kimi-k3-1-pro-261024").is_none());

    let doubao = catalog
        .lookup("doubao-seed-2-1-pro-260628")
        .expect("volcengine official wire alias");
    assert_eq!(doubao.id, "bytedance-seed/seed-2.1-pro");
}

#[test]
fn builtin_applies_v2_reasoning_defaults() {
    let catalog = Catalog::builtin();

    let deepseek = catalog.lookup("deepseek-flash").expect("deepseek alias");
    assert_eq!(deepseek.id, "deepseek/deepseek-v4.1-flash-1017");
    assert_eq!(deepseek.context, Some(1_048_576));
    assert_eq!(deepseek.output, Some(393_216));
    assert_eq!(deepseek.reasoning_efforts, ["low", "high", "max"]);
    let default = deepseek.reasoning_default.as_ref().expect("default effort");
    assert_eq!(default.kind, "effort");
    assert_eq!(default.value, serde_json::json!("high"));

    let anthropic = catalog.lookup("claude-opus-5-5").expect("anthropic alias");
    assert_eq!(anthropic.service_tiers, ["fast"]);
}

#[test]
fn unknown_model_has_no_metadata() {
    assert!(Catalog::builtin().lookup("not-a-real-model").is_none());
}

#[test]
fn ambiguous_short_alias_returns_none() {
    let snapshot = metadata_snapshot(
        r#"
        {"lab": "a", "aliases": ["shared", "a/shared"], "id": "a/shared", "name": "A"},
        {"lab": "b", "aliases": ["shared", "b/shared"], "id": "b/shared", "name": "B"}
        "#,
    );
    let catalog = Catalog::from_json(&snapshot).expect("snapshot");

    assert!(catalog.lookup("shared").is_none());
    assert_eq!(catalog.lookup("a/shared").expect("namespace a").name, "A");
    assert_eq!(catalog.lookup("b/shared").expect("namespace b").name, "B");
}

#[test]
fn load_uses_builtin_when_cache_is_absent_and_rejects_corruption() {
    let directory = tempfile::tempdir().expect("temp directory");
    let loaded = Catalog::load(directory.path()).expect("missing cache uses builtin");
    assert!(loaded.lookup("gpt-5").is_some());

    std::fs::write(directory.path().join(CACHE_FILE), "{").expect("write corrupt cache");
    assert!(Catalog::load(directory.path()).is_err());
}
