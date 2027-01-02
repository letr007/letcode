use super::*;

#[tokio::test]
async fn memory_edit_cites_only_selected_entries_and_counts_the_source() {
    let root = tempfile::tempdir().unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let files = Arc::new(MemoryFiles::new(root.path(), &workspace, 64, 64).unwrap());
    let path = files.path(MemoryScope::User);
    std::fs::write(&path, "原文 [source]\n过期\n").unwrap();
    let mut registry = ToolRegistry::new();
    register(&mut registry, files);
    let args = json!({"scope": "user", "edits": [
        {"find": "原文", "replace": "整理后", "cite_session": false},
        {"find": "过期\n", "replace": "", "cite_session": true},
        {"find": "", "replace": "中文", "cite_session": true}
    ]});
    let missing = registry.call(names::TOOL_MEMORY_EDIT, args.clone()).await;
    assert!(!missing.ok);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "原文 [source]\n过期\n"
    );

    let context = ToolExecutionContext {
        session_id: Some("session-1".into()),
        ..Default::default()
    };
    let result = registry
        .call_with_context(names::TOOL_MEMORY_EDIT, args, context)
        .await;
    assert!(result.ok, "{:?}", result.error);
    let expected = "整理后 [source]\n中文 [session-1]\n";
    assert_eq!(std::fs::read_to_string(path).unwrap(), expected);
    let data = result.data.unwrap();
    assert_eq!(data["citation"], "[session-1]");
    assert_eq!(data["chars"], expected.chars().count());
}

#[tokio::test]
async fn memory_edit_requires_a_citation_choice() {
    let root = tempfile::tempdir().unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let files = Arc::new(MemoryFiles::new(root.path(), &workspace, 64, 64).unwrap());
    let path = files.path(MemoryScope::User);
    std::fs::write(&path, "原文").unwrap();
    let tool = MemoryEditTool(files);
    for edit in [
        json!({"find": "原文", "replace": "更新"}),
        json!({"find": "原文", "replace": "更新", "cite_session": null}),
    ] {
        let args = json!({"scope": "user", "edits": [edit]});
        let context = ToolExecutionContext {
            session_id: Some("session-1".into()),
            ..Default::default()
        };
        assert!(tool.execute_with_context(args, context).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "原文");
    }
}

#[tokio::test]
async fn memory_tools_use_the_files_bound_to_each_registry() {
    let workspace = tempfile::tempdir().unwrap();
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let files = roots.each_ref().map(|root| {
        Arc::new(
            MemoryFiles::new(
                root.path(),
                &crate::workspace::Workspace::open(workspace.path()).unwrap(),
                4,
                8,
            )
            .unwrap(),
        )
    });
    let tools = files.each_ref().map(|files| {
        let mut registry = ToolRegistry::new();
        register(&mut registry, Arc::clone(files));
        registry
    });

    let edit = |text: &str| json!({"scope": "project", "edits": [{"find": "", "replace": text, "cite_session": false}]});
    for (registry, text) in tools.iter().zip(["甲", "乙"]) {
        let result = registry.call(names::TOOL_MEMORY_EDIT, edit(text)).await;
        assert!(result.ok, "{:?}", result.error);
    }
    for (registry, text) in tools.iter().zip(["甲\n", "乙\n"]) {
        let result = registry
            .call(
                names::TOOL_MEMORY_READ,
                json!({"workspace": workspace.path()}),
            )
            .await;
        assert_eq!(result.data.unwrap()["content"], text);
    }

    let path = files[0].path(MemoryScope::Project);
    std::fs::write(&path, [0xff]).unwrap();
    let result = tools[0].call(names::TOOL_MEMORY_EDIT, edit("丙")).await;
    assert!(!result.ok);
    assert_eq!(std::fs::read(path).unwrap(), [0xff]);
}
