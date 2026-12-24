use super::*;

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

    let edit = |text: &str| json!({"scope": "project", "edits": [{"find": "", "replace": text}]});
    for (registry, text) in tools.iter().zip(["甲", "乙"]) {
        let result = registry
            .call(tool_names::TOOL_MEMORY_EDIT, edit(text))
            .await;
        assert!(result.ok, "{:?}", result.error);
    }
    for (registry, text) in tools.iter().zip(["甲\n", "乙\n"]) {
        let result = registry
            .call(
                tool_names::TOOL_MEMORY_READ,
                json!({"workspace": workspace.path()}),
            )
            .await;
        assert_eq!(result.data.unwrap()["content"], text);
    }

    let path = files[0].path(MemoryScope::Project);
    std::fs::write(&path, [0xff]).unwrap();
    let result = tools[0]
        .call(tool_names::TOOL_MEMORY_EDIT, edit("丙"))
        .await;
    assert!(!result.ok);
    assert_eq!(std::fs::read(path).unwrap(), [0xff]);
}
