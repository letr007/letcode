use super::*;
use crate::agent::request_builder::HistoryItem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct RecordingRouteFactory {
    accepted_routes: Vec<ModelRoute>,
    applied_route: Arc<Mutex<Option<ModelRoute>>>,
}

impl crate::agent::PrimaryRouteFactory for RecordingRouteFactory {
    fn prepare_route(&self, route: ModelRoute) -> Result<crate::agent::PreparedPrimaryRoute> {
        if !self.accepted_routes.contains(&route) {
            anyhow::bail!("route is not configured: {}", route.display_name());
        }
        *self.applied_route.lock().expect("capture route") = Some(route.clone());
        let model_id = route.model.clone();
        Ok(crate::agent::PreparedPrimaryRoute::new(
            route,
            crate::configuration::ApiProtocol::Responses,
            std::collections::HashMap::new(),
            std::collections::HashMap::from([(
                model_id,
                crate::agent::request_builder::ModelRequestMetadata {
                    supports_tools: true,
                    supports_reasoning: true,
                    reasoning_effort: Some(
                        crate::agent::request_builder::ModelReasoningEffort::Medium,
                    ),
                    reasoning_efforts: vec![
                        crate::agent::request_builder::ModelReasoningEffort::Medium,
                        crate::agent::request_builder::ModelReasoningEffort::High,
                    ],
                    parallel_tool_calls: true,
                    ..Default::default()
                },
            )]),
            crate::configuration::RetryConfig::default(),
        ))
    }
}

fn temp_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "letcode-session-restore-fast-mode-{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time ok")
            .as_nanos(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed),
    ))
}

use crate::event_store::{
    JOURNAL_SCHEMA_VERSION, JournalRecordEnvelope, TranscriptAssistantTurn, TranscriptEvent,
    TranscriptRecord, journal_scope_for, serialize_journal_record,
};

fn assistant_line(session_id: &str, sequence: u64, text: &str) -> String {
    let record = TranscriptRecord {
        session_id: session_id.into(),
        sequence,
        timestamp_ms: sequence as u128,
        context_branch_id: None,
        event: TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts: vec![crate::projection::protocol_frames::AssistantPart::Text {
                text: text.into(),
            }],
        }),
    };
    let envelope = JournalRecordEnvelope {
        schema_version: JOURNAL_SCHEMA_VERSION,
        event_id: format!("{session_id}:{sequence}"),
        scope: journal_scope_for(&record),
        base_revision: sequence - 1,
        resulting_revision: sequence,
        transaction_id: None,
        transaction_index: None,
        transaction_count: None,
        record,
    };
    String::from_utf8(serialize_journal_record(&envelope).expect("serialize journal record"))
        .expect("journal record is utf8")
}

fn session_with_assistant_answer() -> (std::path::PathBuf, String, std::path::PathBuf) {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).expect("create session dir");
    let mut recorder = TranscriptRecorder::create(&dir).expect("create session");
    let session_id = recorder.session_id().to_string();
    recorder
        .record_session_started("test/model")
        .expect("record session start");
    recorder
        .record_user_message("question")
        .expect("record prompt");
    recorder
        .record_assistant_message("answer")
        .expect("record answer");
    let path = recorder.path().to_path_buf();
    drop(recorder);
    (dir, session_id, path)
}

fn resume_error(dir: &std::path::Path, session_id: &str) -> anyhow::Error {
    match prepare_resume_package(dir, session_id) {
        Ok(_) => panic!("resume must not accept the unfinished tail"),
        Err(error) => error,
    }
}

/// A torn assistant tail makes the resume load fail before any snapshot is built.
#[test]
fn resume_rejects_a_torn_assistant_tail() {
    let (dir, session_id, path) = session_with_assistant_answer();
    let torn = assistant_line(&session_id, 4, "unfinished");
    let mut content = std::fs::read_to_string(&path).expect("read the journal");
    content.push_str(&torn[..torn.len() - 2]);
    std::fs::write(&path, content).expect("append the torn tail");

    let error = resume_error(&dir, &session_id);
    assert!(
        error.to_string().contains("EOF while parsing"),
        "resume must report why the torn tail is unusable: {error}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A complete record without its delimiter is loaded, then blocks the append-open.
#[test]
fn resume_rejects_a_complete_undelimited_assistant_tail() {
    let (dir, session_id, path) = session_with_assistant_answer();
    let mut content = std::fs::read_to_string(&path).expect("read the journal");
    content.push_str(&assistant_line(&session_id, 4, "continuation"));
    std::fs::write(&path, content).expect("append the undelimited tail");

    let error = resume_error(&dir, &session_id);
    assert!(
        error.to_string().contains("append delimiter"),
        "unexpected error: {error}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn test_agent() -> Agent {
    Agent::new("gpt-5.5", 1, 1)
}

fn routed_test_catalog() -> crate::model::ResolvedRuntimeCatalog {
    crate::model::RuntimeConfig::from_toml(
        r#"
active_provider = "primary"

[providers.primary]
protocol = "responses"
default_model = "shared"
[providers.primary.auth]
type = "none"
[providers.primary.endpoints]
base_url = "https://primary.example.invalid/v1"
[providers.primary.models."gpt-5.5"]
[providers.primary.models.shared]
[providers.primary.models.shared.capabilities]
tools = true
parallel_tool_calls = true
reasoning = true
[providers.primary.models.shared.generation]
reasoning_effort = "medium"
reasoning_efforts = ["medium", "high"]

[providers.expert]
protocol = "responses"
default_model = "shared"
[providers.expert.auth]
type = "none"
[providers.expert.endpoints]
base_url = "https://expert.example.invalid/v1"
[providers.expert.models.shared]
[providers.expert.models.shared.capabilities]
tools = true
parallel_tool_calls = true
reasoning = true
[providers.expert.models.shared.generation]
reasoning_effort = "medium"
reasoning_efforts = ["medium", "high"]
"#,
    )
    .expect("parse routed test catalog")
    .resolve(&crate::model::ProtocolRegistry::builtins())
    .expect("resolve routed test catalog")
}

struct SelectiveRouteFactory {
    accepted_routes: Vec<ModelRoute>,
    attempted_routes: Arc<Mutex<Vec<ModelRoute>>>,
}

impl crate::agent::PrimaryRouteFactory for SelectiveRouteFactory {
    fn prepare_route(&self, route: ModelRoute) -> Result<crate::agent::PreparedPrimaryRoute> {
        self.attempted_routes
            .lock()
            .expect("capture attempted route")
            .push(route.clone());
        if !self.accepted_routes.contains(&route) {
            anyhow::bail!("route is not configured: {}", route.display_name());
        }
        Ok(crate::agent::PreparedPrimaryRoute::new(
            route,
            crate::configuration::ApiProtocol::Responses,
            std::collections::HashMap::new(),
            std::collections::HashMap::new(),
            crate::configuration::RetryConfig::default(),
        ))
    }
}

#[test]
fn routed_resume_preserves_image_history_without_decoding_payloads() {
    use crate::agent::{ConfiguredPrimaryRouteFactory, PrimaryRouteFactory as _};
    use crate::projection::user_content::{UserAttachment, UserMessageContent};

    for supports_images in [false, true] {
        for missing_payload in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let config_path = dir.path().join("letcode.toml");
            std::fs::write(
                &config_path,
                format!(
                    r#"
config_version = 1
active_provider = "p"
[providers.p]
protocol = "responses"
model = "current"
[providers.p.auth]
type = "none"
[providers.p.endpoints]
base_url = "https://example.invalid/v1"
[providers.p.models.current.capabilities]
input_images = {current_images}
[providers.p.models.target.capabilities]
input_images = {supports_images}
"#,
                    current_images = !supports_images
                ),
            )
            .unwrap();
            let config = crate::configuration::AppConfig::load_from_path(&config_path).unwrap();
            let factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
                config.providers.clone(),
                config.global.retry.clone(),
                config.runtime_catalog.clone(),
            ));
            let mut agent = Agent::new("current", 1, 1);
            agent.apply_prepared_route(factory.prepare_route(config.active_route()).unwrap());
            agent.set_primary_route_factory(factory);
            let mut target = TranscriptRecorder::create(dir.path()).unwrap();
            target.record_session_started("p/target").unwrap();
            let mut image = UserAttachment::from_bytes("clipboard", "image/png", b"image bytes");
            if missing_payload {
                image.data_url.clear();
            }
            target
                .record_user_message_content(UserMessageContent::new("look", vec![image]))
                .unwrap();
            let id = target.session_id().to_owned();
            drop(target);
            let live = Arc::new(Mutex::new(TranscriptRecorder::create(dir.path()).unwrap()));
            let prepared = prepare_resume_package(dir.path(), &id).unwrap();
            let original_frames = prepared.snapshot.snapshot.active_protocol_frames();
            let install = prepare_routed_resume_install(&agent, &live, prepared, None, None)
                .expect("restoring history does not decode image payloads");
            let (_, usage) = install.commit(&mut agent, &live, config.permissions.mode);
            assert_eq!(live.lock().unwrap().session_id(), id);
            assert_eq!(agent.route_display_name(), "p/target");
            assert_eq!(agent.active_protocol_frames(), original_frames);
            assert_eq!(
                agent.session_token_usage().unwrap().used_tokens,
                usage.used_tokens
            );
            assert!(usage.used_tokens > 0);
        }
    }
}

#[test]
fn session_replacement_starts_with_the_cold_instruction_budget() {
    use crate::session::lifecycle::{
        prepare_new_session_install_with_route, prepare_new_session_package,
    };

    let dir = tempfile::tempdir().unwrap();
    let mut agent = test_agent();
    agent.set_model_catalog(std::collections::HashMap::from([(
        agent.model().to_owned(),
        crate::agent::request_builder::ModelRequestMetadata {
            effective_input_limit_tokens: Some(8192),
            ..Default::default()
        },
    )]));
    let live = Arc::new(Mutex::new(TranscriptRecorder::create(dir.path()).unwrap()));
    let instructions = [crate::guidance::instructions::Instruction {
        path: dir.path().join("AGENTS.md"),
        content: "a".repeat(40_000),
    }];
    let cold = agent.session_token_usage().unwrap();
    agent.install_instructions(&instructions);
    let new =
        prepare_new_session_package(dir.path(), agent.model(), None, agent.subagents_policy())
            .unwrap();
    let install = prepare_new_session_install_with_route(&agent, &live, new, None, None).unwrap();
    install.commit(&mut agent, &live, true);
    assert_eq!(agent.session_token_usage().unwrap(), cold);

    let mut target = TranscriptRecorder::create(dir.path()).unwrap();
    target.record_session_started(agent.model()).unwrap();
    target.record_user_message("question").unwrap();
    let id = target.session_id().to_owned();
    drop(target);
    let resume = prepare_resume_package(dir.path(), id).unwrap();
    let expected =
        restored_session_token_usage(&agent, agent.model(), &resume.snapshot.snapshot).unwrap();
    agent.install_instructions(&instructions);
    agent
        .restore_runtime_snapshot(agent.runtime_snapshot_for_test().clone())
        .unwrap();
    let install = prepare_routed_resume_install(&agent, &live, resume, None, None).unwrap();
    assert!(
        agent
            .session_token_usage()
            .unwrap_err()
            .to_string()
            .contains("protected current context exceeds input budget")
    );
    let (_, usage) = install.commit(&mut agent, &live, PermissionMode::Default);
    assert_eq!(usage, expected);
    assert_eq!(
        agent.session_token_usage().unwrap().used_tokens,
        usage.used_tokens
    );
}

#[test]
fn session_install_estimates_target_memory_before_swapping_snapshots() {
    use crate::session::lifecycle::{
        prepare_new_session_install_with_route, prepare_new_session_package,
    };

    let dir = tempfile::tempdir().unwrap();
    let mut agent = test_agent();
    let live = Arc::new(Mutex::new(TranscriptRecorder::create(dir.path()).unwrap()));
    let workspace = crate::workspace::Workspace::open(dir.path()).unwrap();
    let files =
        crate::guidance::memory::MemoryFiles::new(dir.path(), &workspace, 1000, 2000).unwrap();
    let (initial, errors) = files.snapshot();
    assert!(errors.is_empty());
    let new =
        prepare_new_session_package(dir.path(), agent.model(), None, agent.subagents_policy())
            .unwrap();
    let install =
        prepare_new_session_install_with_route(&agent, &live, new, None, Some(initial.clone()))
            .unwrap();
    assert!(agent.memory_snapshot().is_none());
    install.commit(&mut agent, &live, true);
    assert_eq!(agent.memory_snapshot(), Some(&initial));

    let mut target = TranscriptRecorder::create(dir.path()).unwrap();
    target.record_session_started(agent.model()).unwrap();
    target.record_user_message("question").unwrap();
    let id = target.session_id().to_owned();
    drop(target);
    std::fs::write(
        files.path(crate::guidance::memory::MemoryScope::User),
        "updated memory\n".repeat(40),
    )
    .unwrap();
    let (updated, errors) = files.snapshot();
    assert!(errors.is_empty());
    let resume = prepare_resume_package(dir.path(), id).unwrap();
    let previous =
        restored_session_token_usage(&agent, agent.model(), &resume.snapshot.snapshot).unwrap();
    let install =
        prepare_routed_resume_install(&agent, &live, resume, None, Some(updated.clone())).unwrap();
    assert_eq!(agent.memory_snapshot(), Some(&initial));
    let (_, usage) = install.commit(&mut agent, &live, PermissionMode::Default);
    assert_eq!(agent.memory_snapshot(), Some(&updated));
    assert!(usage.used_tokens > previous.used_tokens);
    assert_eq!(
        usage,
        restored_session_token_usage(&agent, agent.model(), agent.runtime_snapshot_for_test())
            .unwrap()
    );
}

#[test]
fn routed_resume_switches_the_provider_route() {
    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder
        .record_session_started("primary/shared")
        .expect("record session start");
    recorder
        .record_model_changed("primary/shared", "expert/shared")
        .expect("record model change");
    let session_id = recorder.session_id().to_string();
    drop(recorder);

    let mut agent = test_agent();
    agent.set_model("shared");
    agent.set_primary_route(ModelRoute::new("primary", "shared"));
    agent.set_model_catalog(std::collections::HashMap::from([(
        "shared".into(),
        crate::agent::request_builder::ModelRequestMetadata {
            supports_reasoning: true,
            reasoning_effort: Some(crate::agent::request_builder::ModelReasoningEffort::Medium),
            reasoning_efforts: vec![
                crate::agent::request_builder::ModelReasoningEffort::Medium,
                crate::agent::request_builder::ModelReasoningEffort::High,
            ],
            ..Default::default()
        },
    )]));
    let expected_route = ModelRoute::new("expert", "shared");
    agent.set_primary_route(expected_route.clone());
    agent
        .set_reasoning_effort(crate::agent::request_builder::ModelReasoningEffort::High)
        .expect("set previous session effort for the resumed route");
    agent.set_primary_route(ModelRoute::new("primary", "shared"));
    agent.set_resolved_runtime_catalog(Some(routed_test_catalog()));
    let applied_route = Arc::new(Mutex::new(None));
    agent.set_primary_route_factory(Arc::new(RecordingRouteFactory {
        accepted_routes: vec![ModelRoute::new("expert", "shared")],
        applied_route: Arc::clone(&applied_route),
    }));
    let live = Arc::new(Mutex::new(
        TranscriptRecorder::create(&sessions_dir).expect("create live transcript"),
    ));
    let prepared = prepare_resume_package(&sessions_dir, session_id).expect("prepare resume");
    let (notices, token_usage) =
        install_prepared_routed_resume_for_agent(&mut agent, &live, prepared)
            .expect("install routed resume");
    assert_eq!(agent.primary_route(), Some(&expected_route));
    assert_eq!(
        *applied_route.lock().expect("captured route"),
        Some(expected_route)
    );
    assert_eq!(agent.model(), "shared");
    assert!(
        token_usage
            .prompt_composition
            .iter()
            .any(|entry| entry.category == "system" && entry.estimated_tokens > 0)
    );
    assert_eq!(
        agent.reasoning_effort(),
        Some(crate::agent::request_builder::ModelReasoningEffort::Medium),
        "resuming a different session must use the restored route default instead of the previous session effort"
    );
    assert!(notices.is_empty());
    assert_eq!(token_usage.output_tokens, 0);
}

fn assert_unavailable_recorded_model_resume(
    recorded_model: &str,
    fallback_route: Option<ModelRoute>,
    expected_route: ModelRoute,
) {
    let sessions_dir = temp_dir();
    let mut target = TranscriptRecorder::create(&sessions_dir).expect("create target transcript");
    target
        .record_session_started("primary/shared")
        .expect("record target session start");
    target
        .record_model_changed("primary/shared", recorded_model)
        .expect("record invalid target route");
    let target_session_id = target.session_id().to_string();
    drop(target);

    let mut agent = test_agent();
    agent.set_model("shared");
    let current_route = ModelRoute::new("primary", "shared");
    agent.set_primary_route(current_route.clone());
    agent.set_resolved_runtime_catalog(Some(routed_test_catalog()));
    let mut accepted_routes = vec![current_route.clone()];
    if let Some(fallback) = &fallback_route {
        accepted_routes.push(fallback.clone());
    }
    agent.set_primary_route_factory(Arc::new(SelectiveRouteFactory {
        accepted_routes,
        attempted_routes: Arc::new(Mutex::new(Vec::new())),
    }));
    let live = Arc::new(Mutex::new(
        TranscriptRecorder::create(&sessions_dir).expect("create live transcript"),
    ));
    let prepared =
        prepare_resume_package(&sessions_dir, target_session_id).expect("prepare resume");

    let install =
        prepare_routed_resume_install(&agent, &live, prepared, fallback_route.as_ref(), None)
            .expect("unavailable recorded model resumes");
    install.commit(&mut agent, &live, PermissionMode::Default);

    assert_eq!(agent.primary_route(), Some(&expected_route));
    assert_eq!(agent.model(), expected_route.model.as_str());
}

#[test]
fn routed_resume_keeps_the_current_route_when_the_recorded_provider_is_gone() {
    assert_unavailable_recorded_model_resume(
        "missing/shared",
        None,
        ModelRoute::new("primary", "shared"),
    );
}

#[test]
fn routed_resume_keeps_the_current_route_when_the_recorded_model_is_gone() {
    assert_unavailable_recorded_model_resume(
        "primary/missing",
        None,
        ModelRoute::new("primary", "shared"),
    );
}

#[test]
fn routed_resume_falls_back_to_the_configured_default_when_the_recorded_model_is_gone() {
    assert_unavailable_recorded_model_resume(
        "primary/missing",
        Some(ModelRoute::new("primary", "gpt-5.5")),
        ModelRoute::new("primary", "gpt-5.5"),
    );
}

#[test]
fn prepare_resume_rejects_a_session_with_an_active_writer() {
    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder
        .record_session_started("gpt-5.5")
        .expect("record session start");
    recorder
        .record_user_message("still running")
        .expect("record active user message");
    recorder
        .record_turn_started(crate::agent::TurnStartedEvent { turn_id: 1 })
        .expect("record active turn");
    let session_id = recorder.session_id().to_string();
    let path = recorder.path().to_path_buf();
    let before = std::fs::read(&path).expect("read active transcript before resume attempt");

    let error = match prepare_resume_package(&sessions_dir, session_id) {
        Ok(_) => panic!("an active session must not accept a second writer"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("session transcript is already open for writing")
    );
    assert_eq!(
        std::fs::read(path).expect("read active transcript after resume attempt"),
        before,
        "a rejected concurrent resume must not append an interruption"
    );
}

#[test]
fn prepare_resume_interrupts_orphaned_active_turn() {
    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder
        .record_session_started("gpt-5.5")
        .expect("record session start");
    recorder
        .record_user_message("continue")
        .expect("record user message");
    recorder
        .record_turn_started(crate::agent::TurnStartedEvent { turn_id: 7 })
        .expect("record turn start");
    recorder
        .record_assistant_parts(vec![
            crate::projection::protocol_frames::AssistantPart::ToolCall(
                crate::agent::request_builder::HistoryToolCall {
                    call_id: "call-orphan".into(),
                    name: "agent__oracle".into(),
                    arguments_json: "{}".into(),
                },
            ),
        ])
        .expect("record tool batch");
    recorder
        .record_tool_call_started("call-orphan", "agent__oracle", serde_json::json!({}))
        .expect("record tool start");
    let session_id = recorder.session_id().to_string();
    let child_dir = crate::event_store::child_sessions_dir(&sessions_dir);
    let mut child = TranscriptRecorder::create(&child_dir).expect("create child transcript");
    child
        .record_session_started("gpt-5.5")
        .expect("record child session start");
    let child_session_id = child.session_id().to_string();
    child
        .record_subagent_lifecycle(
            "run-orphan",
            &session_id,
            "turn-7",
            "oracle",
            "completed",
            Some("done".into()),
        )
        .unwrap();
    let child_path = child.path().to_owned();
    let child_contents = std::fs::read(&child_path).unwrap();
    drop(child);
    recorder
        .record_subagent_started(
            "run-orphan",
            session_id.clone(),
            "turn-7",
            child_session_id.clone(),
            "oracle",
            "inspect crash",
            1,
        )
        .expect("record subagent start");
    drop(recorder);

    let prepared = prepare_resume_package(&sessions_dir, &session_id).expect("prepare resume");
    assert_eq!(prepared.snapshot.snapshot.current_turn_id, None);
    assert!(
        prepared
            .snapshot
            .snapshot
            .child_sessions
            .iter()
            .any(|child| {
                child.child_session_id == child_session_id && child.status == "interrupted"
            })
    );
    let history = crate::projection::protocol_frames::history_items_from_frames(
        &prepared.snapshot.protocol_frames,
    );
    crate::projection::protocol_frames::validate_history_items_complete(&history, None)
        .expect("repaired history is protocol-complete");

    let records = crate::event_store::read_records(prepared.recorder.path())
        .expect("read repaired transcript");
    assert!(matches!(
        &records[records.len() - 3].event,
        crate::event_store::TranscriptEvent::ToolCallCancelled { call_id, name }
            if call_id == "call-orphan" && name == "agent__oracle"
    ));
    assert!(matches!(
        &records[records.len() - 2].event,
        crate::event_store::TranscriptEvent::SubagentResult {
            run_id,
            child_session_id: result_child_session_id,
            status,
            ..
        } if run_id == "run-orphan"
            && result_child_session_id == &child_session_id
            && status == "interrupted"
    ));
    assert!(matches!(
        records.last().map(|record| &record.event),
        Some(crate::event_store::TranscriptEvent::TurnInterrupted {
            turn_id: Some(7),
            ..
        })
    ));
    assert!(
        crate::session::subagent::SubagentPool::child_sessions(&sessions_dir, &records)
            .iter()
            .any(
                |child| child.child_session_id == child_session_id && child.status == "interrupted"
            )
    );
    let jobs = crate::projection::project_subagent_jobs(&records);
    assert_eq!(jobs[0].status, "interrupted");
    assert!(!jobs[0].active);
    assert_eq!(std::fs::read(child_path).unwrap(), child_contents);
    let repaired_record_count = records.len();
    drop(prepared);

    let prepared =
        prepare_resume_package(&sessions_dir, &session_id).expect("prepare repaired session again");
    assert_eq!(prepared.snapshot.snapshot.current_turn_id, None);
    assert_eq!(
        crate::event_store::read_records(prepared.recorder.path())
            .expect("read idempotently repaired transcript")
            .len(),
        repaired_record_count
    );
}

#[test]
fn resume_repairs_swarm_delegations_in_the_direct_parent_log() -> Result<()> {
    use crate::event_store::{SwarmMember, TranscriptEvent, child_sessions_dir, read_records};

    for child_completed in [false, true] {
        let dir = tempfile::tempdir()?;
        let mut root = TranscriptRecorder::create(dir.path())?;
        root.record_session_started("test/model")?;
        root.record_subagents_policy(&crate::configuration::SubagentsConfig {
            mode: crate::configuration::SubagentMode::Swarm,
            ..Default::default()
        })?;
        let root_id = root.session_id().to_owned();
        let delegate = |parent: &mut TranscriptRecorder, run: &str, depth: u32| -> Result<_> {
            let mut child = TranscriptRecorder::create(child_sessions_dir(dir.path()))?;
            child.record_session_started("test/model")?;
            let member = SwarmMember {
                root_session_id: root_id.clone(),
                parent_session_id: parent.session_id().to_owned(),
                child_session_id: child.session_id().to_owned(),
                depth,
                agent_name: "explorer".into(),
                pool_ordinal: depth,
            };
            for journal in [&mut *parent, &mut child] {
                journal.record_subagent_started(
                    run,
                    &member.parent_session_id,
                    "turn",
                    &member.child_session_id,
                    "explorer",
                    "inspect",
                    depth,
                )?;
            }
            child.record_subagent_lifecycle(
                run,
                &member.parent_session_id,
                "turn",
                "explorer",
                "running",
                None,
            )?;
            child.record_subagent_activation(run.into(), member)?;
            Ok(child)
        };
        let mut parent = delegate(&mut root, "first", 1)?;
        let mut child = delegate(&mut parent, "nested", 2)?;
        parent.record_subagent_lifecycle(
            "first",
            &root_id,
            "turn",
            "explorer",
            "completed",
            None,
        )?;
        root.record_subagent_result(
            "first",
            &root_id,
            "turn",
            parent.session_id(),
            "explorer",
            "completed",
            "done",
        )?;
        if child_completed {
            child.record_subagent_lifecycle(
                "nested",
                parent.session_id(),
                "turn",
                "explorer",
                "completed",
                Some("done".to_owned()),
            )?;
        }
        let initial = crate::session::subagent::swarm::project(dir.path(), root.records())?;
        let active = initial
            .runs
            .iter()
            .find(|job| job.run_id.as_deref() == Some("nested"))
            .unwrap()
            .active;
        assert_eq!(active, !child_completed);
        let parent_path = parent.path().to_owned();
        let child_path = child.path().to_owned();
        let detail = std::fs::read(&child_path)?;
        drop((child, parent, root));

        for _ in 0..2 {
            let prepared = prepare_resume_package(dir.path(), &root_id)?;
            let jobs = crate::session::subagent::SubagentPool::new()
                .swarm_snapshot(dir.path(), prepared.recorder.records())?;
            let nested = jobs
                .runs
                .iter()
                .find(|job| job.run_id.as_deref() == Some("nested"))
                .unwrap();
            assert_eq!(nested.status, "interrupted");
            assert!(!nested.active);
        }
        let records = read_records(&parent_path)?;
        assert_eq!(
            records
                .iter()
                .filter(|record| matches!(&record.event,
                    TranscriptEvent::SubagentResult { run_id, status, .. }
                        if run_id == "nested" && status == "interrupted"
                ))
                .count(),
            1
        );
        assert_eq!(std::fs::read(&child_path)?, detail);
    }
    Ok(())
}

#[test]
fn resume_commits_tasks_from_all_branches_after_the_launching_turn_ended() {
    let dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(dir.path()).unwrap();
    let id = recorder.session_id().to_owned();
    recorder.record_session_started("test").unwrap();
    recorder.record_user_message("base").unwrap();
    recorder
        .record_turn_started(crate::agent::TurnStartedEvent { turn_id: 1 })
        .unwrap();
    recorder
        .record_subagent_started("run", &id, "turn-1", "child", "oracle", "inspect", 1)
        .unwrap();
    recorder
        .record_background_shell_started("bg-1".into(), "build".into())
        .unwrap();
    recorder.record_turn_interrupted(Some(1)).unwrap();
    recorder
        .record_context_branch_created("other", "main", 2, None)
        .unwrap();
    recorder.record_context_checkout("other", 2).unwrap();
    recorder
        .record_user_shell_started("shell".into(), "pwd".into(), Some("other".into()))
        .unwrap();
    let before = recorder.records().len();
    drop(recorder);

    let prepared = prepare_resume_package(dir.path(), &id).unwrap();
    assert_eq!(prepared.snapshot.branch_id, "other");
    let path = prepared.recorder.path();
    let records = crate::event_store::read_records(path).unwrap();
    assert!(matches!(
        &records[before..],
        [
            TranscriptRecord { event: TranscriptEvent::SubagentResult { run_id, status, .. }, context_branch_id: None, .. },
            TranscriptRecord { event: TranscriptEvent::BackgroundShellFinished {
                task_id, result: crate::event_store::BackgroundShellResult::Interrupted
            }, context_branch_id: None, .. },
            TranscriptRecord { event: TranscriptEvent::UserShellFinished { id, command, result: Err(reason) }, context_branch_id: Some(branch), .. }
        ] if run_id == "run" && status == "interrupted" && task_id == "bg-1" && id == "shell" && command == "pwd"
            && reason.contains("Interrupted") && branch == "other"
    ));
    let journal = std::fs::read_to_string(path).unwrap();
    let commit: serde_json::Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(commit["transaction_count"], 3);
    drop(prepared);

    let reopened = prepare_resume_package(dir.path(), &id).unwrap();
    assert_eq!(reopened.recorder.records().len(), records.len());
}

#[test]
fn resume_closes_an_inherited_turn_once_on_each_visible_branch() {
    let dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(dir.path()).unwrap();
    let id = recorder.session_id().to_owned();
    recorder.record_session_started("test").unwrap();
    recorder.record_user_message("question").unwrap();
    recorder.set_current_context_branch_id(Some("main".into()));
    recorder
        .record_turn_started(crate::agent::TurnStartedEvent { turn_id: 1 })
        .unwrap();
    recorder.record_assistant_message("answer").unwrap();
    recorder
        .record_context_branch_created("other", "main", 4, None)
        .unwrap();
    recorder.record_context_checkout("other", 4).unwrap();
    let before = recorder.records().len();
    drop(recorder);

    let prepared = prepare_resume_package(dir.path(), &id).unwrap();
    assert!(prepared.snapshot.snapshot.current_turn_id.is_none());
    assert!(
        prepared
            .snapshot
            .records
            .iter()
            .any(|record| matches!(&record.event, TranscriptEvent::AssistantTurn(_)))
    );
    let appended = &prepared.recorder.records()[before..];
    assert_eq!(appended.len(), 2);
    assert!(appended.iter().all(|record| matches!(
        record.event,
        TranscriptEvent::TurnInterrupted {
            turn_id: Some(1),
            ..
        }
    )));
    assert!(
        appended
            .iter()
            .any(|record| record.context_branch_id.is_none())
    );
    assert!(
        appended
            .iter()
            .any(|record| record.context_branch_id.as_deref() == Some("other"))
    );
    drop(prepared);

    let reopened = prepare_resume_package(dir.path(), &id).unwrap();
    assert_eq!(reopened.recorder.records().len(), before + 2);
}

#[test]
fn prepare_resume_reads_a_completion_recorded_while_a_tool_call_was_open() {
    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder
        .record_session_started("gpt-5.5")
        .expect("record session start");
    recorder
        .record_user_message("wait for the child")
        .expect("record user message");
    recorder
        .record_assistant_parts(vec![
            crate::projection::protocol_frames::AssistantPart::ToolCall(
                crate::agent::request_builder::HistoryToolCall {
                    call_id: "call-wait".into(),
                    name: "agent__wait".into(),
                    arguments_json: "{}".into(),
                },
            ),
        ])
        .expect("record tool batch");
    recorder
        .record_internal_continuation(
            "A background subagent has completed.",
            crate::event_store::InternalContinuationSource::SubagentCompletion,
        )
        .expect("record completion");
    recorder
        .record_tool_call_finished(
            "call-wait",
            "agent__wait",
            true,
            crate::tool::ToolResult::ok("agent__wait", serde_json::json!({"status": "completed"})),
        )
        .expect("record tool result");
    let session_id = recorder.session_id().to_string();
    drop(recorder);

    let prepared = prepare_resume_package(&sessions_dir, &session_id).expect("prepare resume");
    let history = crate::projection::protocol_frames::history_items_from_frames(
        &prepared.snapshot.protocol_frames,
    );
    crate::projection::protocol_frames::validate_history_items_complete(&history, None)
        .expect("resumed history is protocol-complete");
    let output = history
        .iter()
        .position(|item| {
            matches!(
                item,
                crate::agent::request_builder::HistoryItem::ToolOutput { call_id, .. }
                    if call_id == "call-wait"
            )
        })
        .expect("tool output");
    let notice = history
        .iter()
        .position(|item| {
            matches!(
                item,
                crate::agent::request_builder::HistoryItem::InternalContinuation { .. }
            )
        })
        .expect("completion notice");
    assert!(output < notice, "{history:?}");
}

#[test]
fn prepare_resume_repairs_orphaned_turn_on_selected_branch() {
    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder
        .record_session_started("gpt-5.5")
        .expect("record session start");
    recorder
        .record_user_message("base")
        .expect("record base user message");
    recorder
        .record_context_branch_created("history-1", "main", 2, None)
        .expect("record branch");
    recorder
        .record_context_checkout("history-1", 2)
        .expect("record checkout");
    recorder
        .adopt_legacy_linear_branch("history-1")
        .expect("adopt selected branch");
    recorder
        .record_turn_started(crate::agent::TurnStartedEvent { turn_id: 8 })
        .expect("record turn start");
    recorder
        .record_assistant_parts(vec![
            crate::projection::protocol_frames::AssistantPart::ToolCall(
                crate::agent::request_builder::HistoryToolCall {
                    call_id: "call-branch-orphan".into(),
                    name: "agent__oracle".into(),
                    arguments_json: "{}".into(),
                },
            ),
        ])
        .expect("record tool batch");
    let session_id = recorder.session_id().to_string();
    drop(recorder);

    let prepared = prepare_resume_package(&sessions_dir, &session_id).expect("prepare resume");
    assert_eq!(prepared.snapshot.branch_id, "history-1");
    assert_eq!(prepared.snapshot.snapshot.current_turn_id, None);

    let records = crate::event_store::read_records(prepared.recorder.path())
        .expect("read repaired transcript");
    for record in &records[records.len() - 2..] {
        assert_eq!(record.context_branch_id.as_deref(), Some("history-1"));
    }
    assert!(matches!(
        &records[records.len() - 2].event,
        crate::event_store::TranscriptEvent::ToolCallCancelled { call_id, .. }
            if call_id == "call-branch-orphan"
    ));
    assert!(matches!(
        records.last().map(|record| &record.event),
        Some(crate::event_store::TranscriptEvent::TurnInterrupted {
            turn_id: Some(8),
            ..
        })
    ));
}

#[test]
fn restoring_a_session_applies_its_own_fast_mode_or_the_route_default() {
    use crate::model::service_tier::FastModeTier::Fast;
    use crate::session::fast_mode::FastMode;
    for (model, saved, expected, unavailable) in [
        ("gpt-5.5-mini", None, None, false),
        ("gpt-5.5-mini", Some(None), Some(None), false),
        ("gpt-5.5-mini", Some(Some(Fast)), Some(Some(Fast)), false),
        ("claude-4", Some(Some(Fast)), Some(None), true),
    ] {
        let sessions_dir = tempfile::tempdir().unwrap();
        let mut recorder = TranscriptRecorder::create(sessions_dir.path()).unwrap();
        let route = format!("primary/{model}");
        recorder.record_session_started(&route).unwrap();
        recorder
            .record_reasoning_effort_changed(
                "primary/gpt-5.5",
                crate::model::ModelReasoningEffort::High,
            )
            .unwrap();
        recorder
            .record_fast_mode_changed("primary/gpt-5.5".into(), Some(Fast))
            .unwrap();
        if let Some(tier) = saved {
            recorder.record_fast_mode_changed(route, tier).unwrap();
        }
        let session_id = recorder.session_id().to_owned();
        drop(recorder);
        let mut agent = crate::session::service_tier_fixture::routed_agent();
        agent.set_fast_mode(FastMode::new(Some(Fast)));
        let live = Arc::new(Mutex::new(
            TranscriptRecorder::create(sessions_dir.path()).unwrap(),
        ));
        let prepared = prepare_resume_package(sessions_dir.path(), session_id).unwrap();
        let (notices, _) =
            install_prepared_routed_resume_for_agent(&mut agent, &live, prepared).unwrap();
        assert_eq!(agent.model(), model);
        assert_eq!(agent.fast_mode().unwrap().tier_override(), expected);
        assert_eq!(!notices.is_empty(), unavailable);
        let other = agent
            .prepare_primary_route(ModelRoute::new("primary", "gpt-5.5"))
            .unwrap();
        let notices =
            crate::session::settings::apply_model_route(&mut agent, &live, other).unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(
            agent.reasoning_effort(),
            Some(crate::model::ModelReasoningEffort::High)
        );
        assert_eq!(agent.fast_mode().unwrap().tier(), Some(Fast));
    }
}

#[test]
fn subagents_policy_resumes_saved_values_and_defaults_legacy_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let saved = crate::configuration::SubagentsConfig {
        mode: crate::configuration::SubagentMode::Swarm,
        max_depth: 7,
        max_concurrent: 20,
        max_pending_messages: 8,
        max_message_bytes: 1000,
        run_timeout_secs: Some(200),
    };
    for policy in [
        Some(saved.clone()),
        Some(crate::configuration::SubagentsConfig {
            run_timeout_secs: None,
            ..saved
        }),
        None,
    ] {
        let mut target = TranscriptRecorder::create(dir.path()).unwrap();
        target.record_session_started("gpt-5.5").unwrap();
        if let Some(policy) = &policy {
            target.record_subagents_policy(policy).unwrap();
        }
        let target_id = target.session_id().to_string();
        drop(target);
        let mut agent = test_agent();
        agent.set_subagents_policy(crate::configuration::SubagentsConfig {
            mode: crate::configuration::SubagentMode::Swarm,
            max_depth: 2,
            ..Default::default()
        });
        let live = Arc::new(Mutex::new(TranscriptRecorder::create(dir.path()).unwrap()));
        let prepared = prepare_resume_package(dir.path(), &target_id).unwrap();
        let install = prepare_routed_resume_install(&agent, &live, prepared, None, None).unwrap();
        assert_eq!(agent.subagents_policy().max_depth, 2);
        install.commit(&mut agent, &live, PermissionMode::Default);
        assert_eq!(agent.subagents_policy(), &policy.unwrap_or_default());
        assert_eq!(live.lock().unwrap().session_id(), target_id);
    }
}

#[test]
fn subagents_policy_prepare_rejects_invalid_snapshots_without_changing_live_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut agent = test_agent();
    let active_policy = crate::configuration::SubagentsConfig {
        mode: crate::configuration::SubagentMode::Swarm,
        max_depth: 9,
        ..Default::default()
    };
    agent.set_subagents_policy(active_policy.clone());
    let mut live_recorder = TranscriptRecorder::create(dir.path()).unwrap();
    live_recorder
        .record_subagents_policy(&active_policy)
        .unwrap();
    let live_id = live_recorder.session_id().to_string();
    let live = Arc::new(Mutex::new(live_recorder));
    let snapshot = serde_json::to_value(crate::configuration::SubagentsConfig::default()).unwrap();
    let mut malformed = snapshot.clone();
    malformed.as_object_mut().unwrap().remove("max_depth");
    let mut invalid_mode = snapshot.clone();
    invalid_mode["mode"] = serde_json::json!("other");
    let mut invalid = vec![malformed, invalid_mode];
    for field in [
        "max_depth",
        "max_concurrent",
        "max_pending_messages",
        "max_message_bytes",
        "run_timeout_secs",
    ] {
        let mut policy = snapshot.clone();
        policy[field] = serde_json::json!(0);
        invalid.push(policy);
    }
    let mut huge_timeout = snapshot;
    huge_timeout["run_timeout_secs"] = serde_json::json!(u64::MAX);
    invalid.push(huge_timeout);
    for policy in invalid {
        let mut target = TranscriptRecorder::create(dir.path()).unwrap();
        target.record_session_started("gpt-5.5").unwrap();
        let target_id = target.session_id().to_string();
        let path = target.path().to_path_buf();
        drop(target);
        let record = serde_json::json!({
            "journal_schema_version": JOURNAL_SCHEMA_VERSION,
            "event_id": format!("{target_id}:2"), "scope": "global",
            "base_revision": 1, "resulting_revision": 2,
            "session_id": target_id, "sequence": 2, "timestamp_ms": 0,
            "kind": "session_subagents_policy", "policy": policy,
        });
        use std::io::Write;
        writeln!(
            std::fs::OpenOptions::new().append(true).open(path).unwrap(),
            "{record}"
        )
        .unwrap();
        let error = prepare_resume_package(dir.path(), &target_id)
            .err()
            .expect("invalid policy must fail preparation");
        let message = format!("{error:#}");
        assert!(
            message.contains("policy")
                || message.contains("max_depth")
                || message.contains("unknown variant"),
            "{message}"
        );
        assert_eq!(agent.subagents_policy(), &active_policy);
        let live = live.lock().unwrap();
        assert_eq!(live.session_id(), live_id);
        assert_eq!(
            crate::projection::restore_subagents_policy(
                &crate::event_store::read_records(live.path()).unwrap()
            )
            .unwrap(),
            active_policy
        );
    }
}

#[test]
fn resume_restores_an_archived_session_before_loading_it() {
    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder.record_session_started("p/target").unwrap();
    recorder.record_user_message("question").unwrap();
    recorder.record_assistant_message("answer").unwrap();
    let session_id = recorder.session_id().to_string();
    let transcript_path = recorder.path().to_path_buf();
    drop(recorder);

    // A zero-day window makes every transcript idle, so the pass archives
    // without waiting for an aged file.
    let report = crate::event_store::archive::run_archive_pass(
        &sessions_dir,
        crate::event_store::archive::SessionArchiveConfig {
            enabled: true,
            older_than_days: 0,
        },
        crate::event_store::archive::ArchiveBudget::default(),
    )
    .expect("archive pass runs");
    assert_eq!(report.archived_sessions, vec![session_id.clone()]);
    assert!(!transcript_path.exists());

    let prepared = prepare_resume_package(&sessions_dir, &session_id)
        .expect("resume restores the archived family");

    assert_eq!(prepared.session_id, session_id);
    assert!(!prepared.snapshot.records.is_empty());
    assert!(transcript_path.is_file());
    assert!(
        !crate::event_store::archive_index::transcript_path(&sessions_dir, &prepared.session_id)
            .exists()
    );
}

#[test]
fn resume_recovers_when_a_background_archive_moves_the_session() {
    use std::cell::Cell;
    use std::time::{Duration, SystemTime};

    let sessions_dir = temp_dir();
    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder.record_session_started("p/target").unwrap();
    recorder.record_user_message("question").unwrap();
    recorder.record_assistant_message("answer").unwrap();
    let session_id = recorder.session_id().to_string();
    let transcript_path = recorder.path().to_path_buf();
    drop(recorder);

    // The archive pass wins the race: the hook ages the transcript and
    // archives the family before the open happens.
    let archived = Cell::new(false);
    let (records, _recorder) = load_and_open_for_resume_with(&sessions_dir, &session_id, || {
        if archived.replace(true) {
            return;
        }
        let modified = SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&transcript_path)
            .unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        crate::event_store::archive::run_archive_pass(
            &sessions_dir,
            crate::event_store::archive::SessionArchiveConfig::default(),
            crate::event_store::archive::ArchiveBudget::default(),
        )
        .expect("archive pass runs");
    })
    .expect("resume recovers after the transcript was archived");

    assert!(!records.is_empty());
    assert!(transcript_path.is_file(), "the transcript comes back");
    assert!(
        crate::event_store::archive_index::archived_ids(&sessions_dir)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn interrupt_rehydrates_agent_from_transcript() {
    let base_dir = tempfile::tempdir().unwrap();
    let recorder = TranscriptRecorder::create(base_dir.path()).expect("create recorder");
    let transcript = Arc::new(Mutex::new(recorder));

    {
        let mut recorder = transcript.lock().expect("lock recorder");
        recorder
            .record_user_message("unfinished")
            .expect("record user message");
        recorder
            .record_turn_interrupted(Some(1))
            .expect("record turn interrupted");
    }

    let mut agent = test_agent();
    agent
        .restore_session_history(vec![HistoryItem::user("stale dangling")], 0)
        .expect("seed stale history");

    rehydrate_agent_from_transcript(&mut agent, &transcript).expect("rehydrate agent");

    assert!(matches!(
        &agent.history_for_test()[..],
        [HistoryItem::UserMessage { content }, HistoryItem::AssistantTurn { parts, .. }]
            if content.text == "unfinished"
                && crate::projection::protocol_frames::assistant_parts_text(parts).as_deref() == Some("")
    ));
}

#[test]
fn resumed_session_usage_uses_target_agent_and_drops_response_accounting() {
    let mut old_agent = test_agent();
    old_agent
        .restore_session_history(vec![HistoryItem::user("old session ".repeat(2_000))], 99)
        .expect("restore old session");
    let old_usage = old_agent.session_token_usage().expect("old usage");

    let mut target_agent = test_agent();
    target_agent.set_model("target-model");
    target_agent
        .restore_session_history(vec![HistoryItem::user("target session")], 2)
        .expect("restore target session");
    let target_snapshot = target_agent.runtime_snapshot_for_test().clone();
    let prepared_usage =
        restored_session_token_usage(&old_agent, target_agent.model(), &target_snapshot)
            .expect("prepare target usage");

    old_agent
        .restore_new_session_runtime_snapshot(target_snapshot.clone(), 2)
        .expect("install target session");
    old_agent.set_model("target-model");
    let resumed_usage =
        restored_session_token_usage(&old_agent, old_agent.model(), &target_snapshot)
            .expect("resumed usage");

    assert_eq!(
        old_agent.runtime_snapshot_for_test().current_turn_id,
        Some(2)
    );
    assert!(prepared_usage.used_tokens < old_usage.used_tokens);
    assert_eq!(resumed_usage, prepared_usage);
    assert_eq!(resumed_usage.output_tokens, 0);
    assert_eq!(resumed_usage.cached_tokens, 0);
    assert_eq!(resumed_usage.cache_report, None);
    assert!(
        resumed_usage
            .prompt_composition
            .iter()
            .any(|entry| entry.category == "system" && entry.estimated_tokens > 0)
    );
    assert!(
        resumed_usage
            .prompt_composition
            .iter()
            .any(|entry| entry.category == "messages" && entry.estimated_tokens > 0)
    );
}

#[test]
fn failed_candidate_usage_preserves_agent() {
    let mut agent = test_agent();
    agent
        .restore_session_history(vec![HistoryItem::user("old session")], 7)
        .expect("restore old session");
    let model = agent.model().to_string();
    let history = agent.history_for_test().to_vec();
    let runtime_snapshot = agent.runtime_snapshot_for_test().clone();
    let invalid_metadata = crate::agent::request_builder::ModelRequestMetadata {
        effective_input_limit_tokens: Some(0),
        ..Default::default()
    };
    agent.set_model_catalog(std::collections::HashMap::from([(
        String::from("invalid-model"),
        invalid_metadata,
    )]));
    let target_snapshot = test_agent().runtime_snapshot_for_test().clone();

    assert!(restored_session_token_usage(&agent, "invalid-model", &target_snapshot).is_err());

    assert_eq!(agent.model(), model);
    assert_eq!(agent.history_for_test(), history.as_slice());
    assert_eq!(agent.runtime_snapshot_for_test(), &runtime_snapshot);
}
