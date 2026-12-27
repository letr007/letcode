mod integration_tests {
    use tempfile::tempdir;

    #[test]
    fn child_summaries_include_only_children_with_a_transcript() {
        let temp = tempdir().unwrap();
        let child_dir = temp.path().join("children");
        let mut parent = crate::session::TranscriptRecorder::create(temp.path()).unwrap();
        let parent_session_id = parent.session_id().to_string();

        // Two children with a transcript, one of them still running, and a third
        // whose record names a transcript that was never written.
        let mut recorded_children = Vec::new();
        for _ in 0..2 {
            let mut child = crate::session::TranscriptRecorder::create(&child_dir).unwrap();
            recorded_children.push(child.session_id().to_string());
            child.record_user_message("child transcript").unwrap();
        }
        let missing_child = "child-without-transcript".to_string();

        fn start(
            parent: &mut crate::session::TranscriptRecorder,
            run_id: &str,
            parent_session_id: &str,
            child_session_id: &str,
            ordinal: u32,
        ) {
            parent
                .record_subagent_started(
                    run_id,
                    parent_session_id.to_string(),
                    "turn-1",
                    child_session_id,
                    "explorer",
                    "inspect child",
                    ordinal,
                )
                .unwrap();
        }

        start(
            &mut parent,
            "run-1",
            &parent_session_id,
            &recorded_children[0],
            1,
        );
        parent
            .record_subagent_result_structured(
                "run-1".to_string(),
                parent_session_id.clone(),
                "turn-1".to_string(),
                recorded_children[0].clone(),
                "explorer".to_string(),
                "completed".to_string(),
                "finished".to_string(),
                false,
                None,
            )
            .unwrap();
        start(
            &mut parent,
            "run-2",
            &parent_session_id,
            &recorded_children[1],
            2,
        );
        start(&mut parent, "run-3", &parent_session_id, &missing_child, 3);
        let mut summaries = crate::session::child_view::list_child_sessions_for_parent(
            temp.path(),
            parent.records(),
        );
        summaries.sort_by_key(|child| child.pool_ordinal);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].child_session_id, recorded_children[0]);
        assert_eq!(summaries[0].status, "completed");
        assert_eq!(summaries[0].summary, "finished");
        assert_eq!(summaries[1].child_session_id, recorded_children[1]);
        assert_eq!(summaries[1].status, "running");
    }
}
