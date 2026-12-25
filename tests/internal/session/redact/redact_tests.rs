use super::*;

#[test]
#[ignore = "requires LETCODE_PII_MODEL_DIR pointing to the local PII model"]
fn matches_the_reference_spans() {
    let dir = std::env::var("LETCODE_PII_MODEL_DIR").expect("LETCODE_PII_MODEL_DIR is required");
    let model = Model::load(Path::new(&dir)).expect("the model loads");
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../../fixtures/pii_guard_spans.json"))
            .expect("the fixture parses");
    let cancel = AtomicBool::new(false);
    for case in cases {
        let spans = model.detect(&case.text, &cancel).expect("detection runs");
        let got: Vec<(&str, &str, f32)> = spans
            .iter()
            .map(|s| (s.kind, &case.text[s.start..s.end], s.score))
            .collect();
        let want: Vec<(&str, &str, f32)> = case
            .spans
            .iter()
            .map(|s| (s.kind.as_str(), s.text.as_str(), s.score))
            .collect();
        assert_eq!(
            got.iter().map(|(k, t, _)| (*k, *t)).collect::<Vec<_>>(),
            want.iter().map(|(k, t, _)| (*k, *t)).collect::<Vec<_>>(),
            "spans for {:?}",
            case.text
        );
        for ((_, _, got), (_, _, want)) in got.iter().zip(want.iter()) {
            assert!(
                (got - want).abs() < 0.01,
                "score {got:.4} against {want:.4} for {:?}",
                case.text
            );
        }
    }
}

#[test]
#[ignore = "requires LETCODE_PII_MODEL_DIR pointing to the local PII model"]
fn masking_removes_the_values_and_puts_them_back() {
    let dir = std::env::var("LETCODE_PII_MODEL_DIR").expect("LETCODE_PII_MODEL_DIR is required");
    let cache_dir = tempfile::tempdir().unwrap();
    let key_path = cache_dir.path().join("key");
    let ready = Arc::new(Ready {
        model: Model::load(Path::new(&dir)).expect("the model loads"),
        key: masker::load_or_create_key(&key_path, cache_dir.path()).expect("the key loads"),
    });
    let mut masker = Masker::new(ready);
    let cancel = AtomicBool::new(false);
    let text = "联系张伟 13800138000，邮箱 zhang@example.com，key sk-test-secret";
    let masked = masker.mask_tracked(text, &cancel).expect("masking runs");
    assert_ne!(masked, text);
    let values = masker.finish();
    assert_eq!(restore_text(&values, &masked), text);
}

#[derive(serde::Deserialize)]
struct Case {
    text: String,
    spans: Vec<Expected>,
}

#[derive(serde::Deserialize)]
struct Expected {
    kind: String,
    text: String,
    score: f32,
}

#[test]
fn merge_extends_partially_overlapping_secret_spans() {
    let text = r#"token="Authorization: Bearer REAL_SUPER_SECRET_TOKEN_123456"TAIL"#;
    let merged = merge(rules::scan(text));
    assert_eq!(merged.len(), 1);
    assert_eq!(
        &text[merged[0].start..merged[0].end],
        r#"Authorization: Bearer REAL_SUPER_SECRET_TOKEN_123456"TAIL"#
    );

    let extended = merge(vec![
        Span {
            start: 6,
            end: 30,
            kind: "common_secret",
            score: 0.7,
        },
        Span {
            start: 29,
            end: 60,
            kind: "common_secret",
            score: 1.0,
        },
    ]);
    assert_eq!(extended.len(), 1);
    assert_eq!((extended[0].start, extended[0].end), (6, 60));
    assert_eq!(extended[0].score, 1.0);
}
