use super::*;
use crate::agent::request_builder::HistoryItem;
use crate::projection::restore_session_history;
use crate::session::TranscriptRecorder;
use crate::tool::command::ShellResult;
use serde_json::json;

fn shell_result(value: serde_json::Value) -> ShellResult {
    serde_json::from_value(value).expect("shell result deserializes")
}

fn shell_output(text: &str) -> serde_json::Value {
    json!({"text": text, "truncated": false, "local_path": null})
}

fn completed_shell(stdout: &str) -> ShellResult {
    shell_result(json!({
        "shell": "bash",
        "exit_code": 0,
        "cancelled": false,
        "stdout": shell_output(stdout),
        "stderr": shell_output("")
    }))
}

#[test]
fn user_shell_events_persist_and_project_as_one_history_frame() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let mut recorder = TranscriptRecorder::create(directory.path()).expect("create recorder");
    recorder
        .record_user_message("list the files")
        .expect("record user message");
    recorder
        .record_tool_call_started("call-1", "shell__exec", json!({"command": "ls"}))
        .expect("record tool start");
    let committed_start = recorder
        .record_user_shell_started("shell-1".into(), "git status".into(), None)
        .expect("record user shell start")
        .clone();
    recorder
        .record_user_shell_finished(
            "shell-1".into(),
            "git status".into(),
            Ok(completed_shell("clean")),
            None,
        )
        .expect("record user shell finish");
    recorder
        .record_tool_call_finished(
            "call-1",
            "shell__exec",
            true,
            ToolResult {
                ok: true,
                tool: "shell__exec".into(),
                data: Some(json!({"output": "a\nb"})),
                attachments: Vec::new(),
                error: None,
                model_text: None,
            },
        )
        .expect("record tool output");
    recorder
        .record_assistant_message("all set")
        .expect("record assistant message");
    let transcript_path = recorder.path().to_path_buf();
    drop(recorder);

    let records = read_records(&transcript_path).expect("read session transcript");
    let started = records
        .iter()
        .find(|record| matches!(record.event, TranscriptEvent::UserShellStarted { .. }))
        .expect("user shell start persisted");
    assert_eq!(json!(committed_start), json!(started));
    let finished = records
        .iter()
        .find(|record| matches!(record.event, TranscriptEvent::UserShellFinished { .. }))
        .expect("user shell finish persisted");
    assert!(started.event.is_session_content());
    assert!(finished.event.is_session_content());
    assert!(!started.event.is_session_history_entry());
    assert!(finished.event.is_session_history_entry());
    assert!(!record_is_user_message(started));
    assert!(!record_is_user_message(finished));

    let history = restore_session_history(&records).expect("history restores");
    crate::projection::protocol_frames::validate_history_items_complete(&history, None)
        .expect("history stays protocol valid");

    let shell_positions = history
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item, HistoryItem::UserShell { .. }))
        .collect::<Vec<_>>();
    assert_eq!(shell_positions.len(), 1, "only the finish becomes history");
    let (shell_index, item) = shell_positions[0];
    let HistoryItem::UserShell { text } = item else {
        unreachable!()
    };
    assert!(text.starts_with("The following shell command was executed by the user:"));
    assert!(text.contains("command: git status"));
    assert!(text.contains("exit code: 0"));
    assert!(text.contains("stdout:\nclean"));

    let tool_index = history
        .iter()
        .position(|item| matches!(item, HistoryItem::ToolOutput { .. }))
        .expect("tool output restored");
    let assistant_index = history
        .iter()
        .rposition(|item| matches!(item, HistoryItem::AssistantTurn { .. }))
        .expect("assistant turn restored");
    assert!(tool_index < shell_index && shell_index < assistant_index);
    assert!(
        !history
            .iter()
            .any(|item| matches!(item, HistoryItem::InternalContinuation { .. })),
        "user shell must not project as an internal continuation"
    );

    let tree = crate::projection::project_session_history_tree(&records);
    let shell_entry = tree
        .iter()
        .find(|entry| entry.label == "User shell: git status")
        .expect("user shell finish is a session history entry");
    assert_eq!(
        shell_entry.kind,
        crate::projection::SessionHistoryEntryKind::Other
    );
    assert!(shell_entry.user_content.is_none());
    assert!(
        !tree.iter().any(|entry| entry.sequence == started.sequence),
        "the start record stays out of the history tree"
    );
}

#[test]
fn user_shell_failure_cancellation_and_truncation_render_status() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let mut recorder = TranscriptRecorder::create(directory.path()).expect("create recorder");
    recorder
        .record_user_shell_finished(
            "shell-2".into(),
            "false".into(),
            Err("spawn failed".into()),
            None,
        )
        .expect("record failed user shell");
    recorder
        .record_user_shell_finished(
            "shell-3".into(),
            "sleep 60".into(),
            Ok(shell_result(json!({
                "shell": "bash",
                "exit_code": null,
                "cancelled": true,
                "stdout": shell_output(""),
                "stderr": shell_output("")
            }))),
            None,
        )
        .expect("record cancelled user shell");
    recorder
        .record_user_shell_finished(
            "shell-4".into(),
            "seq 1 100000".into(),
            Ok(shell_result(json!({
                "shell": "bash",
                "exit_code": 2,
                "cancelled": false,
                "stdout": {
                    "text": "1\n2",
                    "truncated": true,
                    "local_path": "/tmp/shell-4.out"
                },
                "stderr": shell_output("broken")
            }))),
            None,
        )
        .expect("record truncated user shell");
    let transcript_path = recorder.path().to_path_buf();
    drop(recorder);

    let records = read_records(&transcript_path).expect("read session transcript");
    let history = restore_session_history(&records).expect("history restores");
    let texts = history
        .iter()
        .filter_map(|item| match item {
            HistoryItem::UserShell { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(texts.len(), 3);

    assert!(texts[0].contains("command: false"));
    assert!(texts[0].contains("error: spawn failed"));
    assert!(!texts[0].contains("exit code"));

    assert!(texts[1].contains("status: cancelled"));
    assert!(texts[1].contains("stdout: (empty)"));

    assert!(texts[2].contains("exit code: 2"));
    assert!(texts[2].contains("stderr:\nbroken"));
    assert!(texts[2].contains("stdout was truncated; full output: /tmp/shell-4.out"));
}
