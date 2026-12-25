use super::*;

#[test]
fn osc7501_sequences_follow_protocol_format() {
    assert_eq!(
        TerminalStatus::Idle.osc7501_sequence(),
        "\x1b]7501;state=idle:app=letcode\x1b\\"
    );
    assert_eq!(
        TerminalStatus::Working.osc7501_sequence(),
        "\x1b]7501;state=working:app=letcode\x1b\\"
    );
    assert_eq!(
        TerminalStatus::BlockedQuestion.osc7501_sequence(),
        "\x1b]7501;state=blocked:kind=question:app=letcode\x1b\\"
    );
    assert_eq!(
        TerminalStatus::BlockedPermission.osc7501_sequence(),
        "\x1b]7501;state=blocked:kind=permission:app=letcode\x1b\\"
    );
    assert_eq!(
        TerminalStatus::Done.osc7501_sequence(),
        "\x1b]7501;state=done:app=letcode\x1b\\"
    );
    assert_eq!(
        TerminalStatus::Error.osc7501_sequence(),
        "\x1b]7501;state=error:app=letcode\x1b\\"
    );
}

#[test]
fn status_reporter_deduplicates_and_respects_tty_gate() {
    let mut disabled_out = Vec::new();
    let mut disabled = TerminalStatusReporter::new(false);
    disabled
        .report(&mut disabled_out, TerminalStatus::Working)
        .expect("disabled write");
    disabled
        .settle_on_exit(&mut disabled_out)
        .expect("disabled settle");
    assert!(disabled_out.is_empty());

    let mut out = Vec::new();
    let mut reporter = TerminalStatusReporter::new(true);
    reporter
        .report(&mut out, TerminalStatus::Idle)
        .expect("initial idle");
    reporter
        .report(&mut out, TerminalStatus::Idle)
        .expect("duplicate idle");
    reporter
        .report(&mut out, TerminalStatus::BlockedQuestion)
        .expect("blocked question");
    reporter
        .report(&mut out, TerminalStatus::BlockedPermission)
        .expect("blocked permission");
    assert_eq!(
        String::from_utf8(out).expect("utf8"),
        concat!(
            "\x1b]7501;state=idle:app=letcode\x1b\\",
            "\x1b]7501;state=blocked:kind=question:app=letcode\x1b\\",
            "\x1b]7501;state=blocked:kind=permission:app=letcode\x1b\\",
        )
    );
}

#[test]
fn status_reporter_settles_transient_to_idle_and_retains_final_states_on_drop() {
    for retained in [
        TerminalStatus::Idle,
        TerminalStatus::Done,
        TerminalStatus::Error,
    ] {
        let mut out = Vec::new();
        let mut reporter = TerminalStatusReporter::new(true);
        reporter.report(&mut out, retained).expect("report");
        out.clear();
        reporter
            .settle_on_exit(&mut out)
            .expect("retain final state");
        assert!(out.is_empty(), "{retained:?} should stay untouched on exit");
    }

    for transient in [
        TerminalStatus::Working,
        TerminalStatus::BlockedQuestion,
        TerminalStatus::BlockedPermission,
    ] {
        let mut out = Vec::new();
        let mut reporter = TerminalStatusReporter::new(true);
        reporter.report(&mut out, transient).expect("report");
        out.clear();
        reporter
            .settle_on_exit(&mut out)
            .expect("settle transient state");
        assert_eq!(
            String::from_utf8(out).expect("utf8"),
            TerminalStatus::Idle.osc7501_sequence(),
            "{transient:?} should settle to idle on exit"
        );
    }
}
