use super::*;

#[test]
fn missing_key_is_checked_against_the_bound_session_maps() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let maps = sessions.join("maps");
    std::fs::create_dir_all(&maps).unwrap();
    std::fs::write(maps.join("one.json"), "{}").unwrap();
    let key = key_path(root.path());
    assert!(load_or_create_key(&key, &sessions).is_err());
    assert!(!key.exists());
    let created = load_or_create_key(&key, &root.path().join("other")).unwrap();
    assert_eq!(load_or_create_key(&key, &sessions).unwrap(), created);
}

#[test]
fn one_value_keeps_one_placeholder_and_comes_back() {
    let key = [7u8; 32];
    assert_eq!(
        tag(&key, "SECRET", "sk-test-123"),
        tag(&key, "SECRET", "sk-test-123")
    );
    assert_ne!(tag(&key, "SECRET", "one"), tag(&key, "SECRET", "two"));

    let id = tag(&key, "SECRET", "sk-test-123");
    let name = format!("{{|>SECRET:{id}<|}}");
    let values = HashMap::from([(format!("SECRET:{id}"), "sk-test-123".to_string())]);
    let text =
        format!("auth {name}, again {name} and {{|>SECRET:unknown<|}} {{|l|c|}} {{{{name}}}}");
    assert_eq!(
        restore_values(&values, &text),
        "auth sk-test-123, again sk-test-123 and {|>SECRET:unknown<|} {|l|c|} {{name}}"
    );
    let whole = format!("mail {name} sen");
    assert_eq!(split_placeholder(&whole), (whole.as_str(), ""));
    assert_eq!(
        split_placeholder(&format!("mail {name} {{|>EMA")),
        (format!("mail {name} ").as_str(), "{|>EMA")
    );
}
