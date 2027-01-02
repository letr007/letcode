use super::*;

#[test]
fn memory_prelude_is_stable_across_sessions() {
    let memory_block = |session: &str| {
        let mut agent = Agent::new("m1", 4, 4);
        agent.runtime_snapshot.session_id = Some(session.into());
        agent.install_memory_snapshot(Some(MemorySnapshot {
            user: Some(MemorySection {
                content: "中文 [source-session]".into(),
                limit: 100,
            }),
            project: None,
        }));
        agent
            .turn_prelude()
            .into_iter()
            .find(|message| message.text.starts_with("<memory"))
            .unwrap()
    };
    assert_eq!(memory_block("session-1"), memory_block("session-2"));
}

#[test]
fn memory_prelude_formats_available_sections_and_counts_untrimmed_characters() {
    let mut snapshot = MemorySnapshot {
        user: Some(MemorySection {
            content: "中文\n".into(),
            limit: 2,
        }),
        project: Some(MemorySection {
            content: String::new(),
            limit: 8,
        }),
    };
    assert_eq!(
        snapshot.prompt_message(),
        Some(PromptMessage::system(concat!(
            "<memory>\n",
            "<user_memory chars=\"3\" limit=\"2\">\n",
            "已超出上限，下次写入时先压缩到上限以内。\n",
            "中文\n</user_memory>\n\n",
            "<project_memory chars=\"0\" limit=\"8\">\n\n</project_memory>\n",
            "</memory>"
        )))
    );

    snapshot.user = None;
    assert_eq!(
        snapshot.prompt_message().unwrap().text,
        "<memory>\n<project_memory chars=\"0\" limit=\"8\">\n\n</project_memory>\n</memory>"
    );
    snapshot.project = None;
    assert!(snapshot.prompt_message().is_none());
}
