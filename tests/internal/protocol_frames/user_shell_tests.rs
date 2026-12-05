use super::*;

fn user_shell(text: &str) -> ProtocolItem {
    ProtocolItem::UserShell { text: text.into() }
}

#[test]
fn user_shell_frame_keeps_its_own_kind_and_identity() {
    let item = user_shell("The following shell command was executed by the user:\ncommand: ls");
    let frame = ProtocolFrame::from_history_item(3, &item);

    assert_eq!(frame.kind(), ProtocolFrameKind::UserShell);
    assert_eq!(frame.prompt_source_label(), "user_shell");
    assert_eq!(frame.to_history_item(), item);
    assert_eq!(
        protocol_frame_item_from_history_item(&item),
        ProtocolFrameItem::UserShell {
            text: "The following shell command was executed by the user:\ncommand: ls".into()
        }
    );
    assert_ne!(
        frame.stable_prompt_key(),
        ProtocolFrame::from_history_item(3, &ProtocolItem::internal_continuation("same"))
            .stable_prompt_key()
    );
    assert_ne!(
        frame.stable_prompt_key(),
        ProtocolFrame::from_history_item(3, &ProtocolItem::user("same")).stable_prompt_key()
    );
}

#[test]
fn user_shell_frame_is_not_a_user_prompt_or_tool_group() {
    let history = vec![
        ProtocolItem::user("run the check"),
        user_shell("The following shell command was executed by the user:\ncommand: cargo check"),
        ProtocolItem::assistant("done"),
    ];

    let transcript = analyze_history_items(&history, None).expect("history is valid");
    assert!(transcript.tool_call_groups.is_empty());
    assert_eq!(transcript.frames[1].kind(), ProtocolFrameKind::UserShell);
    assert_eq!(
        history_items_from_frames(&history_items_to_frames(&history)),
        history
    );
}
