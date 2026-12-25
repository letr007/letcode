use super::*;
use crate::command::{CommandIntent, FakeCommand};

#[test]
fn rename_maps_to_backend_and_applies_during_an_active_turn() {
    assert_eq!(
        CommandIntent::Rename(Some("Fix the parser".into())).into_session_command(),
        Some(SessionCommand::RenameSession("Fix the parser".into()))
    );
    assert_eq!(CommandIntent::Rename(None).into_session_command(), None);
    let command = SessionCommand::RenameSession("Fix the parser".into());
    assert!(command.schedule().idle);
    assert_eq!(
        command.active_turn_disposition(),
        crate::session::ActiveTurnCommandDisposition::Immediate
    );
}

#[test]
fn fake_set_maps_to_backend_and_show_stays_local() {
    for client in [
        crate::fake::FakeClient::Auto,
        crate::fake::FakeClient::Codex,
        crate::fake::FakeClient::Anthropic,
    ] {
        assert_eq!(
            CommandIntent::Fake(FakeCommand::Set(Some(client))).into_session_command(),
            Some(SessionCommand::SetFakeClient(Some(client)))
        );
    }
    assert_eq!(
        CommandIntent::Fake(FakeCommand::Show).into_session_command(),
        None
    );
    assert_eq!(
        SessionCommand::SetFakeClient(Some(crate::fake::FakeClient::Codex))
            .active_turn_disposition(),
        crate::session::ActiveTurnCommandDisposition::Defer
    );
}
