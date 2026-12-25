use super::*;

fn kinds(text: &str) -> Vec<(&'static str, &str)> {
    let mut found: Vec<(&'static str, &str)> = scan(text)
        .into_iter()
        .map(|span| (span.kind, &text[span.start..span.end]))
        .collect();
    found.sort();
    found
}

#[test]
fn finds_secrets_and_leaves_ordinary_text_alone() {
    assert_eq!(
        kinds("OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz0123456789"),
        vec![(
            "common_secret",
            "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789"
        )]
    );
    assert_eq!(
        kinds("aws AKIAIOSFODNN7EXAMPLE and gh token ghp_1234567890abcdefghijklmnopqrstuvwx"),
        vec![
            ("common_secret", "AKIAIOSFODNN7EXAMPLE"),
            ("common_secret", "ghp_1234567890abcdefghijklmnopqrstuvwx"),
        ]
    );
    assert_eq!(
        kinds("password=hunter2-not-real next line\nversion 1.2.3 commit 3f9a1c2"),
        vec![("common_secret", "hunter2-not-real")]
    );
    assert!(kinds("order 202409301234567890, total 128.00, build 4.8.2").is_empty());
    assert!(kinds("card 4111111111111112").is_empty());
    assert_eq!(
        kinds("id 11010519491231002X and card 4111111111111111"),
        vec![
            ("account", "11010519491231002X"),
            ("payment_card", "4111111111111111")
        ]
    );
}

#[test]
fn skips_existing_placeholders_without_ignoring_new_secrets() {
    assert!(kinds("{|>COMMON_SECRET:abcd2345<|}").is_empty());
    assert!(kinds("password={|>COMMON_SECRET:abcd2345<|}").is_empty());
    assert!(kinds(r#"password="{|>COMMON_SECRET:abcd2345<|}""#).is_empty());
    assert!(kinds(r#"password=" {|>COMMON_SECRET:abcd2345<|} ""#).is_empty());
    assert_eq!(
        kinds(r#"password="fresh-unredacted-value {|>COMMON_SECRET:abcd2345<|}""#),
        vec![("common_secret", "fresh-unredacted-value")]
    );
    assert_eq!(
        kinds(r#"password="'quoted' {|>COMMON_SECRET:abcd2345<|}""#),
        vec![("common_secret", "'quoted'")]
    );
    assert_eq!(
        kinds(r#"password="{|>COMMON_SECRET:abcd2345<|} fresh-tail""#),
        vec![("common_secret", "fresh-tail")]
    );
    assert_eq!(
        kinds("password={|>COMMON_SECRET:abcd2345<|} token=real-secret-value"),
        vec![("common_secret", "real-secret-value")]
    );
}
