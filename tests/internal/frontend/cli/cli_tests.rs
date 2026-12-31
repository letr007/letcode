use super::render::prefix_lines;
use super::*;

fn cli_view() -> CliView {
    CliView {
        session_id: "session".into(),
        session_title: None,
        model_id: "provider/model".into(),
        model_label: "Model".into(),
        permission_mode_label: "default".into(),
        reasoning_effort: None,
        redact_enabled: false,
        fake_client: None,
        expert_allowed_models: IndexMap::new(),
        expert_follow_main: Default::default(),
        mcp_servers: IndexMap::new(),
    }
}

fn project_cli_event(view: &mut CliView, event: SessionTransportEvent) -> EventMarker {
    present_transport_event(
        event,
        OutputMode::FinalOnly,
        &SessionManager::default(),
        &mut CliRenderer::new(),
        &mut false,
        view,
        &mut String::new(),
        &mut None,
        &mut Vec::new(),
        None,
    )
    .expect("event projection")
}

#[test]
fn permission_mode_changes_only_on_authoritative_event() {
    let mut view = cli_view();
    let marker = project_cli_event(
        &mut view,
        SessionTransportEvent::PermissionModeChanged {
            mode: "safe".into(),
        },
    );

    assert!(marker.permission_mode_changed);
    assert_eq!(view.permission_mode_label, "safe");
}

#[test]
fn permission_error_does_not_change_cli_state() {
    let mut view = cli_view();
    let marker = project_cli_event(
        &mut view,
        SessionTransportEvent::Error(crate::session::ErrorEvent::new("failed")),
    );

    assert!(marker.error);
    assert_eq!(view.permission_mode_label, "default");
}

#[test]
fn reasoning_effort_changes_only_on_authoritative_event() {
    let mut view = cli_view();
    let marker = project_cli_event(
        &mut view,
        SessionTransportEvent::ReasoningEffortChanged {
            effort: ModelReasoningEffort::High,
        },
    );

    assert!(marker.reasoning_effort_changed);
    assert_eq!(view.reasoning_effort, Some(ModelReasoningEffort::High));
}

#[test]
fn terminal_permission_input_parses_once_always_and_denial() {
    assert_eq!(
        permission_approval_from_input("o", true),
        PermissionResponse::AllowOnce
    );
    assert_eq!(
        permission_approval_from_input("a", true),
        PermissionResponse::AllowAlways
    );
    assert_eq!(
        permission_approval_from_input("always", false),
        PermissionResponse::Deny
    );
    assert_eq!(
        permission_approval_from_input("n", true),
        PermissionResponse::Deny
    );
}

#[tokio::test]
async fn prompt_wait_collects_only_the_accepted_submission() {
    let (sender, mut events) = mpsc::unbounded_channel();
    let peer = UserMessageSubmission::new("peer", UserMessageContent::new("peer", Vec::new()));
    let user = UserMessageSubmission::new("user", UserMessageContent::new("user", Vec::new()));
    for event in [
        SessionTransportEvent::QueuedPromptAccepted { prompt: peer },
        SessionTransportEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new(
            "peer output",
        )),
        SessionTransportEvent::Error(crate::session::ErrorEvent::new("peer error")),
        SessionTransportEvent::TurnFinished {
            outcome: crate::session::TurnOutcome::Failed,
        },
        SessionTransportEvent::QueuedPromptAccepted { prompt: user },
        SessionTransportEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new(
            "user output",
        )),
        SessionTransportEvent::TurnFinished {
            outcome: crate::session::TurnOutcome::Completed,
        },
    ] {
        sender.send(event).expect("event receiver");
    }
    let outcome = wait_for_command(
        &SessionManager::default(),
        &mut events,
        &mut cli_view(),
        &mut CliRenderer::new(),
        CommandWait::UntilDone,
        OutputMode::FinalOnly,
        Some("user"),
        None,
    )
    .await
    .expect("user turn completes");
    assert_eq!(outcome.assistant, "user output");
    assert!(outcome.error.is_none());
}

#[tokio::test]
async fn terminal_lines_share_one_input_source() {
    let (sender, lines) = std::sync::mpsc::channel();
    let ready = Arc::new(tokio::sync::Notify::new());
    let input = TerminalInput {
        lines,
        ready: ready.clone(),
    };
    sender.send(Ok("prompt\n".into())).expect("line receiver");
    ready.notify_one();
    assert_eq!(input.next_line().await.expect("prompt line"), "prompt\n");
    sender.send(Ok("y\n".into())).expect("line receiver");
    assert_eq!(input.read_line().expect("permission line"), "y\n");
}

#[tokio::test]
async fn spontaneous_permission_request_uses_terminal_input() {
    let (sender, lines) = std::sync::mpsc::channel();
    sender.send(Ok("y\n".into())).expect("line receiver");
    let input = TerminalInput {
        lines,
        ready: Arc::new(tokio::sync::Notify::new()),
    };
    let (reply, answer) = tokio::sync::oneshot::channel();
    let manager = SessionManager::default();
    present_transport_event(
        SessionTransportEvent::PermissionRequested {
            event: PermissionRequestEvent::new("peer-tool", "shell__exec", "Run command"),
            id: manager.test_permission(reply, false),
        },
        OutputMode::Streaming,
        &manager,
        &mut CliRenderer::new(),
        &mut false,
        &mut cli_view(),
        &mut String::new(),
        &mut None,
        &mut Vec::new(),
        Some(&input),
    )
    .expect("permission event");
    assert_eq!(
        answer.await.expect("permission answer"),
        PermissionResponse::AllowOnce
    );
}

#[test]
fn one_shot_cancels_a_child_question_without_terminal_input() {
    let manager = SessionManager::default();
    let request = QuestionRequest {
        questions: vec![crate::tool::QuestionSpec {
            question: "Continue?".into(),
            header: "Continue".into(),
            options: vec![crate::tool::QuestionOption {
                label: "Yes".into(),
                description: "Proceed".into(),
            }],
            multiple: false,
        }],
    };
    let (reply, mut answer) = tokio::sync::oneshot::channel();
    let id = manager.test_question(reply, &request);
    present_transport_event(
        SessionTransportEvent::ChildQuestionRequested {
            child_session_id: "child".into(),
            request,
            id,
        },
        OutputMode::FinalOnly,
        &manager,
        &mut CliRenderer::new(),
        &mut false,
        &mut cli_view(),
        &mut String::new(),
        &mut None,
        &mut Vec::new(),
        None,
    )
    .unwrap();
    assert!(answer.try_recv().unwrap().unwrap_err().contains("one-shot"));
}

#[tokio::test]
async fn manual_compaction_waits_for_its_accepted_result() {
    for failure in [false, true] {
        let (sender, mut events) = mpsc::unbounded_channel();
        for event in [
            SessionTransportEvent::CompactionCommitted { summary: None },
            SessionTransportEvent::CompactionNoProgress {
                blockers: vec!["automatic".into()],
            },
            SessionTransportEvent::CompactionFailed,
            SessionTransportEvent::Notice(crate::session::NoticeEvent::info("peer notice")),
            SessionTransportEvent::Error(crate::session::ErrorEvent::new("peer error")),
            SessionTransportEvent::Done,
        ] {
            sender.send(event).unwrap();
        }
        let mut view = cli_view();
        let mut renderer = CliRenderer::new();
        let manager = SessionManager::default();
        let waiting = wait_for_command(
            &manager,
            &mut events,
            &mut view,
            &mut renderer,
            CommandWait::UntilManualCompaction,
            OutputMode::FinalOnly,
            None,
            None,
        );
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        sender
            .send(SessionTransportEvent::ManualCompactionStarted)
            .unwrap();
        if failure {
            sender
                .send(SessionTransportEvent::Error(
                    crate::session::ErrorEvent::new("missing credentials"),
                ))
                .unwrap();
        } else {
            sender
                .send(SessionTransportEvent::CompactionCommitted { summary: None })
                .unwrap();
            sender.send(SessionTransportEvent::Done).unwrap();
        }
        let outcome = waiting.await.unwrap();
        assert_eq!(
            outcome.error.as_deref(),
            failure.then_some("missing credentials")
        );
        assert!(outcome.notices.is_empty());
    }
}

#[test]
fn tool_output_prefixes_each_line_once_across_chunks() {
    let mut at_line_start = true;
    assert_eq!(
        prefix_lines(&mut at_line_start, "│ ", "first\nsecond"),
        "│ first\n│ second"
    );
    assert_eq!(
        prefix_lines(&mut at_line_start, "│ ", " continues\nthird\n"),
        " continues\n│ third\n"
    );
    assert!(at_line_start);
}

#[test]
fn multi_selection_parses_indices_and_clears_on_blank() {
    assert_eq!(parse_index_list("1, 3,3", 3), Some(vec![0, 2]));
    assert_eq!(parse_index_list("  ", 3), Some(Vec::new()));
    assert_eq!(parse_index_list("0", 3), None);
    assert_eq!(parse_index_list("4", 3), None);
    assert_eq!(parse_index_list("2,x", 3), None);
}

#[test]
fn session_setting_and_title_events_update_cli_state() {
    let mut view = cli_view();
    let title = project_cli_event(
        &mut view,
        SessionTransportEvent::SessionTitleUpdated {
            session_id: "session".into(),
            title: "Refactor CLI".into(),
        },
    );
    assert!(title.session_title_changed);
    assert_eq!(view.session_title.as_deref(), Some("Refactor CLI"));

    let fake = project_cli_event(
        &mut view,
        SessionTransportEvent::FakeClientChanged {
            client: Some(crate::model::fake::FakeClient::Codex),
        },
    );
    assert!(fake.fake_client_changed);
    assert_eq!(
        view.fake_client,
        Some(crate::model::fake::FakeClient::Codex)
    );

    project_cli_event(
        &mut view,
        SessionTransportEvent::RedactionChanged { enabled: true },
    );
    assert!(view.redact_enabled);

    let experts = project_cli_event(
        &mut view,
        SessionTransportEvent::ExpertAllowedModelsChanged {
            agent_name: "reviewer".into(),
            model_ids: vec!["provider/model".into()],
            follow_main: false,
        },
    );
    assert!(experts.expert_models_changed);
    assert_eq!(
        view.expert_allowed_models["reviewer"],
        vec!["provider/model".to_string()]
    );

    let mcp = project_cli_event(
        &mut view,
        SessionTransportEvent::McpServerUpdated(crate::tool::mcp::McpServerCatalogEntry {
            name: "docs".into(),
            enabled: true,
            status: crate::tool::mcp::McpServerStatus::online_for_test(2),
        }),
    );
    assert!(mcp.mcp_server_changed);
    assert_eq!(view.mcp_servers.get("docs").map(|s| s.enabled), Some(true));
}

#[test]
fn repl_submits_only_standalone_init_as_a_command_prompt() {
    assert_eq!(
        parse_repl_command("  /init\n"),
        ReplCommand::Prompt(crate::agent::init_message())
    );
    assert!(matches!(
        parse_repl_command("/init extra"),
        ReplCommand::Invalid(error) if error.key() == "parse.usage"
    ));
    assert_eq!(
        parse_repl_command("explain /init"),
        ReplCommand::Prompt("explain /init".into())
    );
}

#[test]
fn shell_input_bypasses_prompt_routing() {
    assert_eq!(
        parse_repl_command("! ls -la"),
        ReplCommand::Shell("ls -la".into())
    );
    assert_eq!(
        parse_repl_command("!exit"),
        ReplCommand::Shell("exit".into())
    );
    assert_eq!(parse_repl_command("!"), ReplCommand::ShellPrompt);
    assert_eq!(parse_repl_command("!   "), ReplCommand::ShellPrompt);
    assert_eq!(
        parse_repl_command("plain prompt"),
        ReplCommand::Prompt("plain prompt".into())
    );
}

#[tokio::test]
async fn shell_events_stream_and_finish_outside_model_turns() {
    let mut view = cli_view();
    let mut renderer = CliRenderer::new();
    let mut assistant = String::new();
    let mut error = None;
    let mut notices = Vec::new();
    let mut compaction_pending = false;
    let streamed = present_transport_event(
        SessionTransportEvent::UserShellOutput {
            id: "shell-1".into(),
            session_id: "session".into(),
            stream: crate::tool::ToolOutputStream::Stdout,
            chunk: "hello\n".into(),
        },
        OutputMode::Streaming,
        &SessionManager::default(),
        &mut renderer,
        &mut compaction_pending,
        &mut view,
        &mut assistant,
        &mut error,
        &mut notices,
        None,
    )
    .expect("shell output");
    assert!(streamed.shell_finished.is_none());
    assert!(assistant.is_empty());

    let rejected = present_transport_event(
        SessionTransportEvent::UserShellRejected {
            id: "shell-2".into(),
            session_id: "session".into(),
            error: "duplicate request".into(),
        },
        OutputMode::Streaming,
        &SessionManager::default(),
        &mut renderer,
        &mut compaction_pending,
        &mut view,
        &mut assistant,
        &mut error,
        &mut notices,
        None,
    )
    .expect("shell rejected");
    assert_eq!(rejected.shell_rejected.as_deref(), Some("shell-2"));
    assert!(rejected.shell_finished.is_none());

    for cancelled in [false, true] {
        let finished = present_transport_event(
            SessionTransportEvent::UserShellFinished {
                id: "shell-1".into(),
                session_id: "session".into(),
                result: Ok(crate::tool::command::ShellResult {
                    shell: "bash".into(),
                    exit_code: Some(if cancelled { 143 } else { 0 }),
                    cancelled,
                    stdout: crate::tool::command::ShellOutput {
                        text: "hello\n".into(),
                        truncated: false,
                        local_path: None,
                    },
                    stderr: crate::tool::command::ShellOutput {
                        text: String::new(),
                        truncated: false,
                        local_path: None,
                    },
                }),
            },
            OutputMode::Streaming,
            &SessionManager::default(),
            &mut renderer,
            &mut compaction_pending,
            &mut view,
            &mut assistant,
            &mut error,
            &mut notices,
            None,
        )
        .expect("shell finished");
        assert_eq!(finished.shell_finished.as_deref(), Some("shell-1"));
        assert!(!finished.done);
        assert!(!finished.error);
        assert!(assistant.is_empty());
    }
}

#[test]
fn repl_routes_line_capable_commands_to_cli_handlers() {
    assert_eq!(parse_repl_command("/undo"), ReplCommand::Undo);
    assert_eq!(parse_repl_command("/redo"), ReplCommand::Redo);
    assert_eq!(
        parse_repl_command("/rename nightly build"),
        ReplCommand::Rename("nightly build".into())
    );
    assert_eq!(parse_repl_command("/rename"), ReplCommand::RenamePrompt);
    assert_eq!(
        parse_repl_command("/fake codex"),
        ReplCommand::FakeSet(Some(crate::model::fake::FakeClient::Codex))
    );
    assert_eq!(parse_repl_command("/fake"), ReplCommand::FakeShow);
    assert_eq!(
        parse_repl_command("/tools compact"),
        ReplCommand::ToolsSet(ToolsDisplayMode::Compact)
    );
    assert_eq!(parse_repl_command("/agents"), ReplCommand::AgentsShow);
    assert_eq!(parse_repl_command("/mcp"), ReplCommand::McpShow);
    assert_eq!(parse_repl_command("/skill"), ReplCommand::SkillsShow);
    assert_eq!(parse_repl_command("/config"), ReplCommand::ConfigShow);
    assert_eq!(parse_repl_command("/redact"), ReplCommand::ToggleRedact);
    assert_eq!(parse_repl_command("/child list"), ReplCommand::ChildList);
}

#[test]
fn cli_localizes_identified_messages_in_streaming_output() {
    for mode in [OutputMode::Streaming, OutputMode::FinalOnly] {
        let mut renderer = CliRenderer::new();
        renderer.set_language(Language::ZhCn);
        let mut view = cli_view();
        let mut assistant = String::new();
        let mut error = None;
        let mut notices = Vec::new();
        for event in [
            SessionTransportEvent::Notice(
                crate::session::NoticeEvent::info("original")
                    .with_message_id(crate::session::NoticeId::McpToolsUnavailable)
                    .with_args([("server", "docs"), ("error", "connection refused")]),
            ),
            SessionTransportEvent::Error(
                crate::session::ErrorEvent::new("raw failure")
                    .with_message_id(crate::session::ErrorId::ManualCompactionFailed)
                    .with_args([("error", "raw failure")]),
            ),
            SessionTransportEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new(
                "original model reply",
            )),
        ] {
            present_transport_event(
                event,
                mode,
                &SessionManager::default(),
                &mut renderer,
                &mut false,
                &mut view,
                &mut assistant,
                &mut error,
                &mut notices,
                None,
            )
            .unwrap();
        }
        if matches!(mode, OutputMode::Streaming) {
            assert!(notices[0].contains("无法加载 MCP"));
            assert!(notices[0].contains("docs"));
            assert!(notices[0].contains("connection refused"));
            assert_eq!(error.as_deref(), Some("上下文压缩失败。raw failure"));
        } else {
            assert_eq!(notices, vec!["original"]);
            assert_eq!(error.as_deref(), Some("raw failure"));
        }
        assert_eq!(assistant, "original model reply");
    }
}
