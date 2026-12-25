use super::*;

#[test]
fn cli_options_parse_version_and_update_commands() {
    assert_eq!(
        CliOptions::parse_from(["--version"])
            .expect("version should parse")
            .entry_mode,
        EntryMode::Version
    );
    assert_eq!(
        CliOptions::parse_from(["update"])
            .expect("update should parse")
            .entry_mode,
        EntryMode::Update { check_only: false }
    );
    assert_eq!(
        CliOptions::parse_from(["update", "check"])
            .expect("update check should parse")
            .entry_mode,
        EntryMode::Update { check_only: true }
    );
}

#[test]
fn cli_options_parse_help() {
    assert_eq!(
        CliOptions::parse_from(["--help"])
            .expect("help should parse")
            .entry_mode,
        EntryMode::Help
    );
    assert_eq!(
        CliOptions::parse_from(["-h"])
            .expect("short help should parse")
            .entry_mode,
        EntryMode::Help
    );
    assert!(CliOptions::parse_from(["help", "extra"]).is_err());
}

#[test]
fn cli_options_parse_config_schema_commands() {
    assert_eq!(
        CliOptions::parse_from(["config", "schema"])
            .expect("config schema should parse")
            .entry_mode,
        EntryMode::GenerateSchema { check: false }
    );
    assert_eq!(
        CliOptions::parse_from(["config", "schema", "check"])
            .expect("config schema check should parse")
            .entry_mode,
        EntryMode::GenerateSchema { check: true }
    );
    assert!(CliOptions::parse_from(["config", "schema", "latest"]).is_err());
    assert!(CliOptions::parse_from(["config", "schema", "check", "extra"]).is_err());
}

#[test]
fn cli_options_reject_invalid_args() {
    assert!(CliOptions::parse_from(["--bogus"]).is_err());
    assert!(CliOptions::parse_from(["--prompt"]).is_err());
    assert!(CliOptions::parse_from(["--prompt", "--json"]).is_err());
    assert!(CliOptions::parse_from(["--json"]).is_err());
    assert!(CliOptions::parse_from(["version", "extra"]).is_err());
    assert!(CliOptions::parse_from(["update", "latest"]).is_err());
    assert!(CliOptions::parse_from(["update", "check", "extra"]).is_err());
}

#[test]
fn cli_options_parse_and_validate_fake_flag() {
    for (args, expected_mode, expected_fake) in [
        (
            vec!["--fake", "auto"],
            EntryMode::Tui,
            Some(fake::FakeClient::Auto),
        ),
        (
            vec!["--tui", "--fake", "codex"],
            EntryMode::Tui,
            Some(fake::FakeClient::Codex),
        ),
        (
            vec!["--fake", "anthropic", "--cli"],
            EntryMode::Cli {
                prompt: None,
                json: false,
            },
            Some(fake::FakeClient::Anthropic),
        ),
        (
            vec!["repl", "--fake", "antigravity"],
            EntryMode::Cli {
                prompt: None,
                json: false,
            },
            Some(fake::FakeClient::Antigravity),
        ),
        (
            vec!["-p", "hello", "--json", "--fake", "auto"],
            EntryMode::Cli {
                prompt: Some("hello".into()),
                json: true,
            },
            Some(fake::FakeClient::Auto),
        ),
        (
            vec!["--fake", "codex", "--fake", "off"],
            EntryMode::Tui,
            None,
        ),
        (
            vec!["--fake", "auto", "acp"],
            EntryMode::Acp,
            Some(fake::FakeClient::Auto),
        ),
        (
            vec!["acp", "--fake", "codex"],
            EntryMode::Acp,
            Some(fake::FakeClient::Codex),
        ),
    ] {
        let parsed = CliOptions::parse_from(args.clone()).expect("valid --fake invocation");
        assert_eq!(parsed.entry_mode, expected_mode, "{args:?}");
        assert_eq!(parsed.fake_client, expected_fake, "{args:?}");
    }

    for invalid in [
        vec!["--fake"],
        vec!["--fake", "-p", "hello"],
        vec!["--fake", "bogus"],
        vec!["--fake=auto"],
        vec!["--fake", "auto", "resume", "session-1"],
        vec!["--fake", "off", "resume", "session-1"],
        vec!["resume", "session-1", "--fake", "auto"],
        vec!["--fake", "auto", "serve"],
        vec!["serve", "--fake", "auto"],
        vec!["--fake", "auto", "web"],
        vec!["--fake", "auto", "config", "validate"],
        vec!["--fake", "auto", "--version"],
        vec!["--fake", "auto", "--help"],
        vec!["--fake", "auto", "update"],
        vec!["acp", "--bogus"],
        vec!["-p", "hello", "acp"],
    ] {
        assert!(
            CliOptions::parse_from(invalid.clone()).is_err(),
            "expected error for {invalid:?}"
        );
    }
}
