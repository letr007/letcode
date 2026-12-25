use super::*;
use crate::session::subagent::SubagentStatus;

fn historian_summary(status: SubagentStatus) -> crate::session::subagent::SubagentRunSummary {
    crate::session::subagent::SubagentRunSummary {
        plain_result: false,
        run_id: "run-historian".into(),
        child_session_id: "child-historian".into(),
        agent_name: "historian".into(),
        status,
        failure_kind: None,
        summary: String::new(),
        structured_result: crate::session::subagent::StructuredSubagentResult {
            status: status.as_str().into(),
            summary: String::new(),
            malformed: false,
            findings: Vec::new(),
            files_read: Vec::new(),
            files_changed: Vec::new(),
            commands_run: Vec::new(),
            validation: Vec::new(),
            blockers: Vec::new(),
            next_steps: Vec::new(),
            run_id: "run-historian".into(),
            child_session_id: "child-historian".into(),
            raw_excerpt: None,
        },
    }
}

#[test]
fn dropped_historian_run_emits_a_child_terminal_only_when_dropped() {
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    emit_historian_terminal_on_drop(&tx, &Ok(historian_summary(SubagentStatus::Completed)));
    assert!(
        rx.try_recv().is_err(),
        "a completed historian published its own terminal"
    );
    for status in [SubagentStatus::Cancelled, SubagentStatus::TimedOut] {
        emit_historian_terminal_on_drop(&tx, &Ok(historian_summary(status)));
        assert!(matches!(
            rx.try_recv(),
            Ok(SessionTransportEvent::ChildSessionEvent {
                event: SessionEvent::Interrupted,
                ..
            })
        ));
    }
}
