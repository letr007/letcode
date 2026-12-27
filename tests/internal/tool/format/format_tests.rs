use super::*;
use serde_json::json;

#[test]
fn tool_title_replaces_the_raw_command_label() {
    assert_eq!(
        format_tool_call(
            "shell__exec",
            &json!({"command": "cargo install-local --locked", "title": "安装本地构建"})
        ),
        "shell__exec 安装本地构建"
    );
}

#[test]
fn missing_or_blank_title_keeps_the_raw_command_label() {
    assert_eq!(
        format_tool_call("shell__exec", &json!({"command": "cargo check"})),
        "shell__exec cargo check"
    );
    assert_eq!(
        format_tool_call(
            "shell__exec",
            &json!({"command": "cargo check", "title": "  "})
        ),
        "shell__exec cargo check"
    );
}
