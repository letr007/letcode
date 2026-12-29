use super::*;

fn shell_tool(arguments: &str) -> ToolView {
    ToolView {
        timing: Default::default(),
        call_id: "call-1".into(),
        name: "shell__exec".into(),
        summary: "shell__exec fallback".into(),
        arguments: Some(arguments.into()),
        output: None,
        status: ToolExecutionStatus::Succeeded,
    }
}

#[test]
fn shell_card_header_prefers_the_command_title() {
    let tool = shell_tool(r#"{"command":"cargo test","title":"运行测试"}"#);
    assert_eq!(shell_card_title(&tool, Some("cargo test")), "运行测试");
}

#[test]
fn shell_card_header_keeps_the_raw_command_without_a_title() {
    let tool = shell_tool(r#"{"command":"[Console]::OutputEncoding.WebName; chcp"}"#);
    assert_eq!(
        shell_card_title(&tool, Some("[Console]::OutputEncoding.WebName; chcp")),
        "[Console]::OutputEncoding.WebName; chcp"
    );
}
