use super::*;

#[test]
fn retained_output_pages_follow_byte_offsets_across_utf8_boundaries() {
    let (handle, launch) = ToolShellHandle::prepare("utf8".into());
    let mut sink = lock(&launch.sink);
    sink.push(&vec![b'x'; INLINE_BUFFER_BYTES - 1]).unwrap();
    sink.push("中文🙂".as_bytes()).unwrap();
    drop(sink);
    drop(launch);

    let state = ShellTaskState::Exited { code: Some(0) };
    let first = handle
        .output(state.clone(), 0, INLINE_BUFFER_BYTES)
        .unwrap();
    assert_eq!(first.text.len(), INLINE_BUFFER_BYTES - 1);
    let mut offset = first.next_offset;
    let mut text = String::new();
    while offset < first.total_bytes {
        let page = handle.output(state.clone(), offset, 1).unwrap();
        assert!(page.next_offset > offset);
        assert_eq!(page.total_bytes, first.total_bytes);
        text.push_str(&page.text);
        offset = page.next_offset;
    }
    assert_eq!(text, "中文🙂");
}

#[test]
fn a_live_page_can_resume_a_split_character() {
    let (handle, launch) = ToolShellHandle::prepare("split".into());
    let mut sink = lock(&launch.sink);
    sink.persist().unwrap();
    let bytes = "中".as_bytes();
    sink.push(&bytes[..2]).unwrap();
    let page = handle.output(ShellTaskState::Running, 0, 32).unwrap();
    assert!(page.text.is_empty());
    sink.push(&bytes[2..]).unwrap();
    let next = handle
        .output(ShellTaskState::Running, page.next_offset, 32)
        .unwrap();
    assert_eq!(next.text, "中");
    assert_eq!(next.next_offset, next.total_bytes);
}

#[test]
fn log_io_errors_reach_the_writer_and_reader() {
    let (handle, launch) = ToolShellHandle::prepare("log".into());
    let mut sink = lock(&launch.sink);
    sink.persist().unwrap();
    sink.push(b"first").unwrap();
    let path = sink.output_path().unwrap();
    sink.file = Some(File::open(&path).unwrap());
    assert!(sink.push(b"missing").is_err());
    assert_eq!(sink.total_bytes(), 5);
    std::fs::write(path, b"fir").unwrap();
    assert_eq!(
        handle.output(ShellTaskState::Running, 0, 2).unwrap().text,
        "fi"
    );
    assert!(handle.output(ShellTaskState::Running, 2, 3).is_err());
}
