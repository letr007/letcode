use super::Values;
use crate::event_store::{EventWriter, TranscriptEvent, child_sessions_dir};
use crate::session::redact::{Redactor, restore_text, session_restore_map};
use std::sync::Arc;

#[test]
fn session_maps_follow_the_log_writer_across_main_and_child_reopenings() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let left = Redactor::new(root.path(), &sessions);
    let right = Redactor::new(root.path(), &sessions);
    for directory in [sessions.clone(), child_sessions_dir(&sessions)] {
        let mut writer = EventWriter::create(&directory).unwrap();
        let id = writer.session_id().to_owned();
        let open = || {
            EventWriter::open(&directory, &id, false, |_| Ok(()))
                .unwrap()
                .0
        };
        writer
            .append_record(
                TranscriptEvent::SessionStarted {
                    model: "model".into(),
                },
                None,
            )
            .unwrap();
        let stale = left.bind_writer(&writer);
        let first = Values::from([("EMAIL:aaaaaaaa".into(), "first".into())]);
        stale.lock().unwrap().add(&first).unwrap();
        let original = session_restore_map(&left, Some(&id)).unwrap();
        assert!(Arc::ptr_eq(
            &original,
            &session_restore_map(&left, Some(&id)).unwrap()
        ));
        assert_eq!(
            session_restore_map(&right, Some(&id)).as_deref(),
            Some(&first)
        );
        drop(writer);

        let mut writer = open();
        let other = right.bind_writer(&writer);
        other
            .lock()
            .unwrap()
            .add(&Values::from([("EMAIL:bbbbbbbb".into(), "second".into())]))
            .unwrap();
        assert_eq!(original.as_ref(), &first);
        assert_eq!(
            restore_text(
                &session_restore_map(&left, Some(&id)).unwrap(),
                "{|>EMAIL:bbbbbbbb<|}"
            ),
            "second"
        );
        assert!(
            stale
                .lock()
                .unwrap()
                .add(&Values::from([("EMAIL:cccccccc".into(), "late".into())]))
                .is_err()
        );

        writer.replace_sink_for_test(crate::event_store::sync_failing_sink(Arc::default()));
        writer
            .append_record(
                TranscriptEvent::ModelChanged {
                    previous_model: "model".into(),
                    new_model: "next".into(),
                },
                None,
            )
            .unwrap_err();
        let reopened = open();
        let current = left.bind_writer(&reopened);
        current
            .lock()
            .unwrap()
            .add(&Values::from([("EMAIL:dddddddd".into(), "third".into())]))
            .unwrap();
        assert!(
            other
                .lock()
                .unwrap()
                .add(&Values::from([("EMAIL:eeeeeeee".into(), "late".into())]))
                .is_err()
        );
        let snapshot = session_restore_map(&right, Some(&id)).unwrap();
        assert_eq!(
            restore_text(
                &snapshot,
                "{|>EMAIL:aaaaaaaa<|} {|>EMAIL:bbbbbbbb<|} {|>EMAIL:dddddddd<|}"
            ),
            "first second third"
        );
        assert_eq!(snapshot.len(), 3);
    }
}

#[test]
fn side_map_freezes_parent_values_and_keeps_new_values_in_memory() {
    let root = tempfile::tempdir().unwrap();
    let redactor = Redactor::new(root.path(), root.path());
    let parent = EventWriter::create(root.path()).unwrap();
    let parent_map = redactor.bind_writer(&parent);
    let first = Values::from([("EMAIL:aaaaaaaa".into(), "first".into())]);
    parent_map.lock().unwrap().add(&first).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let side = EventWriter::in_memory(scratch.path());
    let side_map = redactor.bind_writer(&side);
    crate::session::redact::copy_session_map(&parent_map, &side_map).unwrap();
    let next = Values::from([("EMAIL:bbbbbbbb".into(), "next".into())]);
    parent_map.lock().unwrap().add(&next).unwrap();
    assert_eq!(*side_map.lock().unwrap().snapshot().unwrap(), first);
    side_map
        .lock()
        .unwrap()
        .add(&Values::from([("EMAIL:cccccccc".into(), "side".into())]))
        .unwrap();
    assert_eq!(parent_map.lock().unwrap().snapshot().unwrap().len(), 2);
    drop(side_map);
    assert!(session_restore_map(&redactor, Some(side.session_id())).is_none());

    let children = child_sessions_dir(scratch.path());
    let mut child = EventWriter::create(&children).unwrap();
    child
        .append_record(
            TranscriptEvent::SessionStarted {
                model: "reviewer".into(),
            },
            None,
        )
        .unwrap();
    let child_id = child.session_id().to_owned();
    let child_map = redactor.bind_writer(&child);
    child_map.lock().unwrap().add(&next).unwrap();
    drop(child_map);
    drop(child);
    let reopened = EventWriter::open(&children, &child_id, false, |_| Ok(()))
        .unwrap()
        .0;
    let reopened_map = redactor.bind_writer(&reopened);
    assert_eq!(*reopened_map.lock().unwrap().snapshot().unwrap(), next);
    assert!(
        !root
            .path()
            .join("maps")
            .join(format!("{child_id}.json"))
            .exists()
    );
}

#[test]
fn new_placeholders_require_a_readable_existing_map() {
    let root = tempfile::tempdir().unwrap();
    let writer = EventWriter::create(root.path()).unwrap();
    let redactor = Redactor::new(root.path(), root.path());
    let map = redactor.bind_writer(&writer);
    let path = root
        .path()
        .join("maps")
        .join(format!("{}.json", writer.session_id()));
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    let incomplete = br#"{"EMAIL:aaaaaaaa":"first""#;
    std::fs::write(&path, incomplete).unwrap();
    assert!(session_restore_map(&redactor, Some(writer.session_id())).is_none());
    let values = Values::from([("EMAIL:bbbbbbbb".into(), "second".into())]);
    assert!(map.lock().unwrap().add(&values).is_err());
    assert_eq!(std::fs::read(path).unwrap(), incomplete);
}
