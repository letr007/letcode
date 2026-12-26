use super::*;
use crate::session::{
    ReasoningDoneEvent, SessionEvent, ToolCancelledEvent, ToolFinishedEvent, ToolOutcome,
    ToolOutputDeltaEvent, TurnOutcome,
};
use crate::tool::ToolOutputStream::{Stderr, Stdout};
use SessionTransportEvent as Event;

fn output(call_id: &str, stream: ToolOutputStream, chunk: &str) -> Event {
    Event::ToolOutputDelta(ToolOutputDeltaEvent::new(call_id, stream, chunk))
}

#[test]
fn reply_keeps_complete_text_in_order_until_commit() {
    let mut state = OutputState::default();
    let long = "文".repeat(24_000);
    for text in [&long[..], "末尾"] {
        state.apply(&Event::ReasoningDelta(ReasoningDeltaEvent::new("r", text)));
    }
    for text in [&long[..], "回答"] {
        state.apply(&Event::AssistantDelta(
            AssistantDeltaEvent::with_message_id("m", text),
        ));
    }
    state.apply(&Event::ReasoningDelta(ReasoningDeltaEvent::new(
        "other", "next",
    )));
    state.apply(&Event::AssistantDelta(
        AssistantDeltaEvent::with_message_id("n", "more"),
    ));
    let snapshot = state.clone();
    let [
        ReplyPart::Reasoning(reasoning),
        ReplyPart::Assistant(assistant),
        ReplyPart::Reasoning(other),
        ReplyPart::Assistant(next),
    ] = snapshot.reply.as_slice()
    else {
        panic!("expected interleaved reasoning and text");
    };
    assert_eq!(reasoning.item_id, "r");
    assert_eq!(reasoning.delta, format!("{long}末尾"));
    assert_eq!(assistant.message_id.as_deref(), Some("m"));
    assert_eq!(assistant.delta, format!("{long}回答"));
    assert_eq!(other.item_id, "other");
    assert_eq!(next.message_id.as_deref(), Some("n"));

    state.apply(&Event::ReasoningDone(ReasoningDoneEvent::new(
        "r",
        "committed",
    )));
    state.apply(&Event::AssistantDone {
        message_id: Some("m".into()),
    });
    assert_eq!(state.reply, snapshot.reply[2..]);
    state.apply(&Event::ReasoningDone(ReasoningDoneEvent::new(
        "other", "next",
    )));
    state.apply(&output("early", Stdout, "still running"));
    state.apply(&Event::AssistantPersisted {
        sequence: 12,
        last_message: None,
    });
    assert!(state.reply.is_empty());
    assert_eq!(
        state.tools["early"].chunks().collect::<Vec<_>>(),
        [(Stdout, "still running")]
    );
}

#[test]
fn tool_windows_share_one_utf8_tail_between_streams_per_call() {
    let mut state = OutputState::default();
    let text = "x".repeat(64 * 1024 - 3);
    state.apply(&output("a", Stdout, &format!("文{text}")));
    state.apply(&output("b", Stderr, "old"));
    state.apply(&output("a", Stderr, "!!"));
    let snapshot = state.clone();
    state.apply(&output("a", Stdout, "tail"));
    state.apply(&output("b", Stdout, &format!("🌍{text}")));
    assert_eq!(
        snapshot.tools["a"].chunks().collect::<Vec<_>>(),
        [(Stdout, text.as_str()), (Stderr, "!!")]
    );
    assert_eq!(
        state.tools["a"].chunks().collect::<Vec<_>>(),
        [(Stdout, &text[3..]), (Stderr, "!!"), (Stdout, "tail")]
    );
    assert_eq!(
        state.tools["b"].chunks().collect::<Vec<_>>(),
        [(Stdout, text.as_str())]
    );
    state.apply(&output("a", Stdout, &text));
    let tail = state.tools["a"]
        .chunks()
        .map(|(_, chunk)| chunk)
        .collect::<String>();
    assert_eq!(tail, format!("ail{text}"));
    state.apply(&Event::ToolFinished(ToolFinishedEvent::new(
        "a",
        "shell__exec",
        "done",
        ToolOutcome::Success,
    )));
    assert!(!state.tools.contains_key("a"));
    assert!(state.tools.contains_key("b"));
    state.apply(&Event::ToolCancelled(ToolCancelledEvent::new(
        "b",
        "shell__exec",
    )));
    assert!(state.tools.is_empty());
}

#[test]
fn user_shells_survive_parent_turns_and_child_output_stays_separate() {
    let mut state = OutputState::default();
    state.apply(&Event::AssistantDelta(AssistantDeltaEvent::new("parent")));
    state.apply(&output("same", Stdout, "tool"));
    for (stream, chunk) in [(Stdout, "out"), (Stderr, "error")] {
        state.apply(&Event::UserShellOutput {
            id: "same".into(),
            session_id: "parent".into(),
            stream,
            chunk: chunk.into(),
        });
    }
    let snapshot = state.clone();
    for event in [
        SessionEvent::AssistantDelta(AssistantDeltaEvent::new("child")),
        SessionEvent::ToolOutputDelta(ToolOutputDeltaEvent::new("same", Stdout, "child")),
        SessionEvent::Done,
    ] {
        state.apply(&Event::ChildSessionEvent {
            child_session_id: "child".into(),
            agent_name: None,
            parent_tool_call_id: None,
            event,
        });
    }
    assert_eq!(state, snapshot);
    state.apply(&Event::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    assert!(state.reply.is_empty());
    assert!(state.tools.is_empty());
    state.apply(&Event::TurnStarted);
    assert_eq!(
        state.shells["same"].chunks().collect::<Vec<_>>(),
        [(Stdout, "out"), (Stderr, "error")]
    );
    state.apply(&Event::UserShellFinished {
        id: "same".into(),
        session_id: "parent".into(),
        result: Err("stopped".into()),
    });
    assert!(state.shells.is_empty());
}
