use super::*;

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
        snapshot.prompt_message(Some("session-1")),
        Some(PromptMessage::system(concat!(
            "<memory session=\"session-1\">\n",
            "<user_memory chars=\"3\" limit=\"2\">\n",
            "已超出上限，下次写入时先压缩到上限以内。\n",
            "中文\n</user_memory>\n\n",
            "<project_memory chars=\"0\" limit=\"8\">\n\n</project_memory>\n",
            "</memory>"
        )))
    );

    snapshot.user = None;
    assert_eq!(
        snapshot.prompt_message(None).unwrap().text,
        "<memory>\n<project_memory chars=\"0\" limit=\"8\">\n\n</project_memory>\n</memory>"
    );
    snapshot.project = None;
    assert!(snapshot.prompt_message(None).is_none());
}
