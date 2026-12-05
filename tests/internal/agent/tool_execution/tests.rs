use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

fn test_parallel_batch_record(call: &HistoryToolCall) -> ParallelBatchRecord {
    ParallelBatchRecord {
        record: ToolExecutionRecord {
            history_output: None,
            call_id: call.call_id.clone(),
            tool_name: call.name.clone(),
            permission_class: crate::permission::ToolPermissionClass::Read,
            status: ToolExecutionStatus::Executed,
            rejection: None,
            output: ToolResult::ok(&call.name, serde_json::json!({})),
            effects: ToolEffects {
                kind: ToolEffectKind::Read,
                primary_path: None,
                edited_paths: Vec::new(),
                command: None,
            },
        },
        completion: ToolSpanCompletion::new(tracing::Span::none()),
    }
}

#[tokio::test]
async fn dropping_parallel_join_future_aborts_the_tool_task() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let completed = Arc::new(AtomicBool::new(false));
    let call = HistoryToolCall {
        call_id: "call-1".into(),
        name: "test-tool".into(),
        arguments_json: "{}".into(),
    };
    let task_started = Arc::clone(&started);
    let task_release = Arc::clone(&release);
    let task_completed = Arc::clone(&completed);
    let task_call = call.clone();
    let task = tokio::spawn(async move {
        task_started.notify_one();
        task_release.notified().await;
        task_completed.store(true, Ordering::Release);
        test_parallel_batch_record(&task_call)
    });
    let parallel = ParallelToolCall {
        call,
        args: serde_json::json!({}),
        permission_class: crate::permission::ToolPermissionClass::Read,
        turn_id: 0,
        task: Some(task),
    };
    started.notified().await;

    let mut join = Box::pin(parallel.join());
    let pending = std::future::poll_fn(|cx| match join.as_mut().poll(cx) {
        std::task::Poll::Pending => std::task::Poll::Ready(()),
        std::task::Poll::Ready(_) => panic!("tool task unexpectedly completed"),
    });
    pending.await;
    drop(join);
    release.notify_one();
    for _ in 0..3 {
        tokio::task::yield_now().await;
    }
    assert!(!completed.load(Ordering::Acquire));
}

#[test]
fn tools_with_their_own_wait_lifecycle_are_exempt_from_global_timeout() {
    for name in [
        tool_names::TOOL_QUESTION,
        tool_names::TOOL_SHELL_EXEC,
        tool_names::TOOL_SHELL_WAIT,
        tool_names::TOOL_AGENT_WAIT,
    ] {
        assert_eq!(non_shell_tool_timeout_secs(Some(60), name), None);
    }
    assert_eq!(
        non_shell_tool_timeout_secs(Some(60), tool_names::TOOL_FS_READ),
        Some(60)
    );
}

#[tokio::test]
async fn preview_subagent_with_external_paths_requests_approval_with_preview() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("secret.txt");
    std::fs::write(&outside_file, "secret").unwrap();

    let mut agent = Agent::new("model", 4, 4);
    agent.set_primary_route(crate::config::ModelRoute::new("test", "model"));
    let mut recorder = crate::transcript::TranscriptRecorder::create(dir.path()).unwrap();
    recorder.record_session_started("test/model").unwrap();
    let recorder = std::sync::Arc::new(std::sync::Mutex::new(recorder));
    let (control, _controls) = tokio::sync::mpsc::unbounded_channel();
    crate::session::runner::AgentRunner::silent_with_transcript(recorder)
        .with_subagent_runtime(
            crate::subagent::SubagentPool::new(),
            dir.path().into(),
            Default::default(),
            Default::default(),
            String::new(),
            Some(control),
            None,
        )
        .install_subagent_delegate_for_test(&mut agent);
    agent.prepare_subagent_runtime().unwrap();

    let call = HistoryToolCall {
        call_id: "call-explore".into(),
        name: tool_names::TOOL_AGENT_EXPLORE.into(),
        arguments_json: serde_json::json!({
            "objective": "inspect external file",
            "allowed_paths": [outside_file],
        })
        .to_string(),
    };
    let observed_preview = std::sync::Arc::new(std::sync::Mutex::new(None));
    let preview_slot = std::sync::Arc::clone(&observed_preview);
    let mut approve = move |request: PermissionRequest| {
        *preview_slot.lock().unwrap() = request.preview;
        async { Ok::<PermissionApproval, anyhow::Error>(PermissionApproval::Deny) }
    };

    let outcome = preflight_subagent_tool_call(&mut agent, &call, &mut approve)
        .await
        .unwrap();
    assert!(matches!(outcome, SubagentPreflight::Rejected(_)));
    let preview = observed_preview
        .lock()
        .unwrap()
        .clone()
        .expect("external access preview");
    assert!(preview.contains("Outside-workspace access requested:"));
    assert!(preview.contains("secret.txt"));
}
