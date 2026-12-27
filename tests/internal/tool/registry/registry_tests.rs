use super::*;
use async_trait::async_trait;
use serde_json::{Value, json};

struct DynamicTool(&'static str);

#[async_trait]
impl ToolHandler for DynamicTool {
    fn name(&self) -> &str {
        self.0
    }

    fn description(&self) -> &str {
        "dynamic test tool"
    }

    fn parameters(&self) -> Value {
        json!({"type": "object"})
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        Ok(args)
    }
}

#[tokio::test]
async fn dynamic_registration_and_unknown_tool_lookup() {
    let mut registry = ToolRegistry::new();
    registry
        .try_register(DynamicTool("example__dynamic"))
        .expect("dynamic tool registration must succeed");
    assert!(registry.contains("example__dynamic"));

    let result = registry.call("missing__tool", json!({})).await;
    assert!(!result.ok);
    assert_eq!(
        result.error.expect("unknown tool error").message,
        "unknown tool: missing__tool"
    );
}

#[test]
fn registration_rejects_an_existing_parallel_override_for_exclusive_tool() {
    let mut registry = ToolRegistry::new();
    registry
        .set_parallelism_overrides([("example__dynamic".to_string(), ToolParallelism::Parallel)])
        .expect("unknown tool override remains pending until registration");

    let error = registry
        .try_register(DynamicTool("example__dynamic"))
        .expect_err("late registration must apply the existing override constraint");
    assert!(error.to_string().contains("does not declare parallel"));
    assert!(!registry.contains("example__dynamic"));
}

#[tokio::test]
async fn scoped_tools_use_their_managers_history_and_artifacts() {
    let project = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let workspace = Arc::new(Workspace::open(project.path()).unwrap());
    let sessions = storage.path().join("sessions");
    let tools = |directory| {
        let manager = crate::session::SessionManager::new(Arc::clone(&workspace), directory);
        let mut tools = ToolRegistry::for_workspace(Arc::clone(&workspace));
        tools.bind_session_storage(manager.tool_storage());
        tools.register(DynamicTool("web__fetch"));
        tools
    };
    let parent = tools(sessions.clone());
    let child = parent.scoped(ToolScope::FullAccess);
    let other = tools(storage.path().join("other"));

    let mut recorder = crate::session::TranscriptRecorder::create(
        crate::event_store::child_sessions_dir(&sessions),
    )
    .unwrap();
    recorder.record_session_started("model").unwrap();
    recorder.record_user_message("from child").unwrap();
    let leaf = recorder.records().last().unwrap().sequence;
    recorder.record_user_message("later from child").unwrap();
    let id = recorder.session_id().to_owned();
    let context = ToolExecutionContext {
        history_cursor: Some(HistoryCursor {
            session_id: id.clone(),
            branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
            leaf_sequence: Some(leaf),
        }),
        ..ToolExecutionContext::default()
    };
    let query = json!({"query": "from child"});
    let search = child
        .call_with_context("context__search", query.clone(), context.clone())
        .await;
    assert!(search.ok, "{search:?}");
    assert_eq!(search.data.unwrap()["total"], 1);
    assert!(
        !other
            .call_with_context("context__search", query, context.clone())
            .await
            .ok
    );

    let original = crate::tool::fold_artifact::write_artifact(
        crate::tool::fold_artifact::FETCH_ARTIFACT_DIR,
        id.as_bytes(),
        "txt",
    )
    .await
    .unwrap();
    let args = json!({"folded": true, "local_path": original});
    let transient = child.call("web__fetch", args.clone()).await;
    assert_eq!(transient.data.as_ref(), Some(&args));
    let result = child.call_with_context("web__fetch", args, context).await;
    std::fs::remove_file(original).unwrap();
    assert!(result.ok, "{result:?}");
    let data = result.data.unwrap();
    let retained = Path::new(data["local_path"].as_str().unwrap());
    assert!(retained.starts_with(sessions.join("artifacts").join(&id)));
    assert_eq!(std::fs::read_to_string(retained).unwrap(), id);
    assert!(parent.is_trusted_artifact_path(retained));
    assert!(!other.is_trusted_artifact_path(retained));
}

#[tokio::test]
async fn clock_reports_the_same_utc_instant_in_both_formats() {
    let tools = ToolRegistry::default_tools();
    let result = tools.call("clock__curr_time", json!({})).await;
    let data = result.data.unwrap();
    let utc = httpdate::parse_http_date(data["utc"].as_str().unwrap()).unwrap();
    let seconds = utc.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(seconds, data["unix_ms"].as_u64().unwrap() / 1000);
    assert_eq!(
        tools.parallelism("clock__curr_time"),
        ToolParallelism::Parallel
    );
    assert_eq!(
        tools.parallelism("workflow__sleep"),
        ToolParallelism::Exclusive
    );
}
