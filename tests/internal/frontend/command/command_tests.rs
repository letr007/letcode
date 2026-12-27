use super::*;

#[test]
fn renders_structured_parse_errors_for_each_language() {
    let error = CommandParseError::unknown_command("/bogus");
    assert_eq!(error.key(), "parse.unknown_command");
    assert_eq!(error.args(), [("command".into(), "/bogus".into())]);
    assert_eq!(
        error.render_with(|key, args| {
            crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En)
                .t_fmt(key, args)
        }),
        "Unknown command: /bogus. Type /help for available local commands."
    );
    assert_eq!(
        error.render_with(|key, args| {
            crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::ZhCn)
                .t_fmt(key, args)
        }),
        "未知命令：/bogus。输入 /help 查看可用的本地命令。"
    );
}

#[test]
fn parses_language_aliases_and_values() {
    assert_eq!(
        parse_command("/language"),
        Ok(CommandIntent::Language(None))
    );
    assert_eq!(parse_command("/lang"), Ok(CommandIntent::Language(None)));
    assert_eq!(
        parse_command("/language zh-CN"),
        Ok(CommandIntent::Language(Some("zh-CN".into())))
    );
    assert_eq!(
        parse_command("/lang en"),
        Ok(CommandIntent::Language(Some("en".into())))
    );
    assert_eq!(
        parse_command("/lang en zh-CN"),
        Err(CommandParseError::usage("/lang [en|zh-CN]"))
    );
}

#[test]
fn parses_rename_title() {
    assert_eq!(parse_command("/rename"), Ok(CommandIntent::Rename(None)));
    assert_eq!(
        parse_command("/rename Fix the parser"),
        Ok(CommandIntent::Rename(Some("Fix the parser".into())))
    );
}

#[test]
fn parses_config_command() {
    assert_eq!(parse_command("/config"), Ok(CommandIntent::ConfigShow));
    assert_eq!(
        parse_command("/config extra"),
        Err(CommandParseError::new("Usage: /config"))
    );
}

#[test]
fn fast_command_selects_a_service_tier() {
    assert_eq!(parse_command("/fast"), Ok(CommandIntent::FastShow));
    assert_eq!(
        parse_command("/fast fast"),
        Ok(CommandIntent::FastSet(Some(
            crate::model::service_tier::FastModeTier::Fast
        )))
    );
    assert_eq!(parse_command("/fast off"), Ok(CommandIntent::FastSet(None)));
    assert_eq!(
        parse_command("/fast ultrafast"),
        Ok(CommandIntent::FastSet(Some(
            crate::model::service_tier::FastModeTier::Ultrafast
        )))
    );
}

#[test]
fn reasoning_commands_select_persistent_explicitly() {
    for command in ["/reasoning persistent", "/think persistent"] {
        assert_eq!(
            parse_command(command),
            Ok(CommandIntent::ReasoningSet(ModelReasoningEffort::Custom(
                "persistent".into()
            )))
        );
    }
    assert_eq!(
        parse_command("/persistent on"),
        Err(CommandParseError::usage("/persistent"))
    );
}

#[test]
fn toggles_request_redaction() {
    assert_eq!(parse_command("/redact"), Ok(CommandIntent::ToggleRedact));
    assert_eq!(
        parse_command("/redact on"),
        Err(CommandParseError::new("Usage: /redact"))
    );
}

#[test]
fn rejects_unknown_and_invalid_commands_locally() {
    assert_eq!(
        parse_command("/bogus"),
        Err(CommandParseError::new(
            "Unknown command: /bogus. Type /help for available local commands."
        ))
    );
    assert_eq!(
        parse_command("/MODEL gpt-5.5"),
        Err(CommandParseError::new(
            "Unknown command: /MODEL. Type /help for available local commands."
        ))
    );
    assert_eq!(
        parse_command("/model a b"),
        Err(CommandParseError::new("Usage: /model <id>"))
    );
    assert_eq!(
        parse_command("/fast now"),
        Err(CommandParseError::with_args(
            "parse.unknown_fast_tier",
            [("tier", "now")],
        ))
    );
    assert_eq!(
        parse_command("/compact now"),
        Err(CommandParseError::new("Usage: /compact"))
    );
    for retired in ["/branch", "/checkout"] {
        assert_eq!(
            parse_command(retired),
            Err(CommandParseError::new(format!(
                "Unknown command: {retired}. Type /help for available local commands."
            )))
        );
    }
    assert_eq!(
        parse_command("/scrollbar maybe"),
        Err(CommandParseError::with_args("parse.unknown_scrollbar", []))
    );
    assert_eq!(
        parse_command("/panel"),
        Ok(CommandIntent::PanelSet(PanelMode::Toggle))
    );
    assert_eq!(
        parse_command("/panel on"),
        Ok(CommandIntent::PanelSet(PanelMode::Visible))
    );
    assert_eq!(
        parse_command("/panel off"),
        Ok(CommandIntent::PanelSet(PanelMode::Hidden))
    );
    assert_eq!(
        parse_command("/panel maybe"),
        Err(CommandParseError::with_args("parse.unknown_panel", []))
    );
    assert_eq!(
        parse_command("/theme bad!id"),
        Err(CommandParseError::with_args("parse.unknown_theme", []))
    );
    assert_eq!(
        parse_command("/theme tokyonight"),
        Ok(CommandIntent::Theme(ThemeCommand::Set("tokyonight".into())))
    );
    assert_eq!(
        parse_command("/theme wireframe"),
        Ok(CommandIntent::Theme(ThemeCommand::Set("wireframe".into())))
    );
    assert_eq!(
        parse_command("/theme sunset"),
        Ok(CommandIntent::Theme(ThemeCommand::Set("sunset".into())))
    );
    assert_eq!(
        parse_command("/fake"),
        Ok(CommandIntent::Fake(FakeCommand::Show))
    );
    assert_eq!(
        parse_command("/fake auto"),
        Ok(CommandIntent::Fake(FakeCommand::Set(Some(
            crate::model::fake::FakeClient::Auto
        ))))
    );
    assert_eq!(
        parse_command("/fake codex"),
        Ok(CommandIntent::Fake(FakeCommand::Set(Some(
            crate::model::fake::FakeClient::Codex
        ))))
    );
    assert_eq!(
        parse_command("/fake anthropic"),
        Ok(CommandIntent::Fake(FakeCommand::Set(Some(
            crate::model::fake::FakeClient::Anthropic
        ))))
    );
    assert_eq!(
        parse_command("/fake off"),
        Ok(CommandIntent::Fake(FakeCommand::Set(None)))
    );
    assert_eq!(
        parse_command("/fake maybe"),
        Err(CommandParseError::with_args(
            "parse.unknown_fake",
            [("value", "maybe")]
        ))
    );
    for input in ["@", "@fixer", "@explorer inspect src/", "@unknown foo"] {
        assert_eq!(
            parse_command(input),
            Ok(CommandIntent::Prompt(input.into()))
        );
    }
    assert_eq!(
        parse_command("/explore inspect src/main.rs"),
        Err(CommandParseError::new(
            "Unknown command: /explore. Type /help for available local commands."
        ))
    );
    assert_eq!(
        parse_command("/fixer wire child view"),
        Err(CommandParseError::new(
            "Unknown command: /fixer. Type /help for available local commands."
        ))
    );
    assert_eq!(
        parse_command("/child"),
        Ok(CommandIntent::Child(ChildNavigation::Toggle))
    );
    assert_eq!(
        parse_command("/child first"),
        Ok(CommandIntent::Child(ChildNavigation::First))
    );
    assert_eq!(
        parse_command("/child next"),
        Ok(CommandIntent::Child(ChildNavigation::Next))
    );
    assert_eq!(
        parse_command("/child prev"),
        Ok(CommandIntent::Child(ChildNavigation::Prev))
    );
    assert_eq!(
        parse_command("/child previous"),
        Ok(CommandIntent::Child(ChildNavigation::Prev))
    );
    assert_eq!(
        parse_command("/children"),
        Err(CommandParseError::unknown_command("/children"))
    );
    assert_eq!(
        parse_command("/parent"),
        Err(CommandParseError::unknown_command("/parent"))
    );
    assert_eq!(
        parse_command("/child Session-Id"),
        Ok(CommandIntent::Child(ChildNavigation::Session(
            "Session-Id".into()
        )))
    );
    assert_eq!(
        parse_command("/reasoning absurd"),
        Err(CommandParseError::with_args(
            "parse.unknown_reasoning_effort",
            [("value", "absurd")]
        ))
    );
    assert_eq!(parse_command("/display"), Ok(CommandIntent::DisplayShow));
    assert_eq!(
        parse_command("/display 0"),
        Ok(CommandIntent::DisplaySet(DisplayMode::Result))
    );
    assert_eq!(
        parse_command("/display compact"),
        Ok(CommandIntent::DisplaySet(DisplayMode::Compact))
    );
    assert_eq!(
        parse_command("/display 2"),
        Ok(CommandIntent::DisplaySet(DisplayMode::Standard))
    );
    assert_eq!(
        parse_command("/display full"),
        Ok(CommandIntent::DisplaySet(DisplayMode::Full))
    );
    assert_eq!(
        parse_command("/display verbose"),
        Err(CommandParseError::new(
            "Usage: /display <result|compact|standard|full>",
        ))
    );
    assert_eq!(parse_command("/tools"), Ok(CommandIntent::ToolsShow));
    assert_eq!(
        parse_command("/tools 0"),
        Ok(CommandIntent::ToolsSet(ToolsDisplayMode::Result))
    );
    assert_eq!(
        parse_command("/tools result"),
        Ok(CommandIntent::ToolsSet(ToolsDisplayMode::Result))
    );
    assert_eq!(
        parse_command("/tools 1"),
        Ok(CommandIntent::ToolsSet(ToolsDisplayMode::Compact))
    );
    assert_eq!(
        parse_command("/tools detailed"),
        Ok(CommandIntent::ToolsSet(ToolsDisplayMode::Detailed))
    );
    assert_eq!(
        parse_command("/tool-output off"),
        Ok(CommandIntent::ToolsSet(ToolsDisplayMode::Compact))
    );
    assert_eq!(
        parse_command("/tools verbose"),
        Err(CommandParseError::with_args("parse.unknown_tools", []))
    );
}

#[test]
fn rename_maps_to_backend_and_applies_during_an_active_turn() {
    assert_eq!(
        CommandIntent::Rename(Some("Fix the parser".into())).into_session_command(),
        Some(SessionCommand::RenameSession("Fix the parser".into()))
    );
    assert_eq!(CommandIntent::Rename(None).into_session_command(), None);
    let command = SessionCommand::RenameSession("Fix the parser".into());
    assert_eq!(
        command.active_turn_disposition(),
        crate::session::ActiveTurnCommandDisposition::Immediate
    );
}

#[test]
fn fake_set_maps_to_backend_and_show_stays_local() {
    for client in [
        crate::model::fake::FakeClient::Auto,
        crate::model::fake::FakeClient::Codex,
        crate::model::fake::FakeClient::Anthropic,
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
        SessionCommand::SetFakeClient(Some(crate::model::fake::FakeClient::Codex))
            .active_turn_disposition(),
        crate::session::ActiveTurnCommandDisposition::Defer
    );
}

#[test]
fn side_commands_keep_the_question_verbatim_and_local() {
    for name in ["/side", "/btw"] {
        assert_eq!(parse_command(name), Ok(CommandIntent::Side(String::new())));
        let command = parse_command(&format!("{name}  /new   or\n  /resume? ")).unwrap();
        assert_eq!(command, CommandIntent::Side("/new   or\n  /resume?".into()));
        assert!(command.into_session_command().is_none());
    }
}
