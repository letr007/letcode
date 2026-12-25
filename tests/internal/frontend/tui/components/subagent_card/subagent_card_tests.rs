use super::*;
use crate::frontend::tui::i18n::Language;

#[test]
fn every_reported_subagent_status_is_localized() {
    let translator = Translator::new(Language::ZhCn);
    let terminal = [
        crate::session::subagent::SubagentStatus::Running,
        crate::session::subagent::SubagentStatus::Completed,
        crate::session::subagent::SubagentStatus::Failed,
        crate::session::subagent::SubagentStatus::BudgetExhausted,
        crate::session::subagent::SubagentStatus::Cancelled,
        crate::session::subagent::SubagentStatus::TimedOut,
    ]
    .map(|status| status.as_str());
    let projected = [
        "preparing",
        "approval",
        "approved",
        "denied",
        "error",
        "interrupted",
    ];
    for raw in terminal.into_iter().chain(projected) {
        let text = subagent_status_text(raw, &translator);
        assert_ne!(text, raw, "{raw} is not localized");
    }
}

#[test]
fn unknown_subagent_status_passes_through() {
    let translator = Translator::new(Language::ZhCn);
    assert_eq!(
        subagent_status_text("changes_requested", &translator),
        "changes_requested"
    );
}

#[test]
fn every_state_flag_is_localized() {
    let translator = Translator::new(Language::ZhCn);
    for flag in ["background", "active", "malformed", "hard", "logical"] {
        assert_ne!(subagent_state_flag_label(flag, &translator), flag);
    }
}
