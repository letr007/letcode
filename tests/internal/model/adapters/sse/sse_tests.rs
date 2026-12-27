use super::IncrementalSseFramer;

#[test]
fn sse_framer_events_do_not_depend_on_chunk_boundaries_or_newline_style() {
    let source = "\u{feff}event: a\r\ndata: one\r\ndata: two\r\n\r\ndata: three\n\n";

    let mut byte_wise = IncrementalSseFramer::new();
    let mut events = Vec::new();
    for byte in source.as_bytes() {
        events.extend(byte_wise.push(&[*byte]).expect("push byte"));
    }
    events.extend(byte_wise.finish().expect("finish"));

    let mut whole = IncrementalSseFramer::new();
    let mut once = whole.push(source.as_bytes()).expect("push whole");
    once.extend(whole.finish().expect("finish"));

    assert_eq!(events, once);
    assert_eq!(once.len(), 2);
    assert_eq!(once[0].event.as_deref(), Some("a"));
    assert_eq!(once[0].data, "one\ntwo");
    assert_eq!(once[1].event, None);
    assert_eq!(once[1].data, "three");
}

#[test]
fn sse_framer_dispatches_on_cr_and_treats_a_following_lf_as_part_of_it() {
    let mut framer = IncrementalSseFramer::new();
    assert!(framer.push(b"data: one\r").unwrap().is_empty());
    assert!(framer.push(b"").unwrap().is_empty());
    let events = framer.push(b"\ndata: two\r\r").unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, "one\ntwo");
}
